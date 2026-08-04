//! WP-F.1/F.2：PgMemoryBackend — pgvector 记忆后端连接管理 + schema 初始化。
//!
//! # 两种连接模式
//!
//! - **external**（主路径）：接受外部 `DATABASE_URL` 字符串，连现有 PG 实例。
//!   测试、开发、外部托管 PG 场景均走此路径。
//!
//! - **embedded**（WP-F.2 已实现）：随 agentx 二进制封装的本地 PG 实例，
//!   daemon 启动时自动 spawn，unix socket 单 agent 独占。
//!   打包路径：`home/runtime/pg/bin/{initdb,postgres,pg_ctl}`
//!   数据目录：`home/data/pgvector-db/`（initdb 幂等）
//!   Socket：`home/run/pg/`（不监听 TCP，单进程独占）
//!
//!   降级路径（开发/测试有外部 PG 时）：设 `AX_DATABASE_URL` 即走 external。
//!
//! # schema
//!
//! `ensure_schema(dim)` 创建以下结构（幂等，IF NOT EXISTS）：
//! - `CREATE EXTENSION IF NOT EXISTS vector`
//! - `memory_entries` 表（字段与 §4.4 设计稿对齐）
//! - HNSW 向量索引（按 cosine 距离；选 hnsw 而非 ivfflat：hnsw 建空表无需 lists
//!   参数，更适合动态增长场景）
//!
//! # 查询风格
//!
//! 全部使用 `sqlx::query` / `sqlx::query_as` 运行时检查，**禁用 `query!` 编译期宏**，
//! 确保 `cargo build` 不依赖数据库连接。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Arc, Mutex, OnceLock};

use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use thiserror::Error;

/// 进程级嵌入式 PG 句柄注册表（Weak·按 data_dir keyed）。
///
/// 多调用点幂等安全：daemon 内多个 MemoryManager 初始化点都会走 connect_embedded——
/// 首个调用点 spawn 并持有 Arc；后续调用点 upgrade 共享同一实例；
/// 全部 backend drop（Weak 失效）后，下次调用重新 spawn。
/// 防止「第二个调用点再 spawn → 撞 postmaster.pid 锁 → 其 handle Drop 误杀共享实例」。
static EMBEDDED_PG_REGISTRY: OnceLock<
    Mutex<HashMap<PathBuf, std::sync::Weak<EmbeddedPgHandle>>>,
> = OnceLock::new();

fn embedded_pg_registry()
-> &'static Mutex<HashMap<PathBuf, std::sync::Weak<EmbeddedPgHandle>>> {
    EMBEDDED_PG_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Vec<f32> → pgvector 文本协议 '[f1,f2,...]'。
///
/// pgvector 接受此文本格式并通过 SQL `$1::vector` 隐式转换，
/// 避免依赖 pgvector crate（其 sqlx feature 要求 sqlx 0.9，与本仓库 0.8 冲突）。
fn vec_to_pgvector_text(v: &[f32]) -> String {
    let inner = v
        .iter()
        .map(|f| {
            if f.is_finite() {
                format!("{f}")
            } else {
                "0".to_string() // NaN/Inf 替换为 0，避免 PG 拒绝
            }
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("[{inner}]")
}

/// 在自包含 bundle `runtime/pg/usr/lib/postgresql/<maj>/` 下定位 PG bin + pkglib 目录。
///
/// 返回 `(bin_dir, pkglib_dir)`，即 `.../bin` 与 `.../lib`（含 vector.so）。挑含
/// `postgres` 的最高 major 版本目录；不硬编码 pg major。找不到返回 None。
fn locate_embedded_pg_dirs(pg_root: &Path) -> Option<(PathBuf, PathBuf)> {
    let base = pg_root.join("usr/lib/postgresql");
    let mut candidates: Vec<(u32, PathBuf)> = std::fs::read_dir(&base)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().join("bin/postgres").exists())
        .map(|e| {
            let maj = e
                .file_name()
                .to_string_lossy()
                .parse::<u32>()
                .unwrap_or(0);
            (maj, e.path())
        })
        .collect();
    candidates.sort_by_key(|(maj, _)| *maj);
    let (_, ver_dir) = candidates.pop()?;
    Some((ver_dir.join("bin"), ver_dir.join("lib")))
}

/// PG 后端操作错误。
#[derive(Debug, Error)]
pub enum PgBackendError {
    #[error("database connection failed: {0}")]
    Connection(#[from] sqlx::Error),
    #[error("schema initialization failed: {0}")]
    Schema(String),
    #[error("embedded postgres binary missing: {0}")]
    EmbeddedBinaryMissing(String),
    #[error("embedded postgres spawn failed: {0}")]
    EmbeddedSpawnFailed(String),
    #[error("embedded postgres socket not ready after {0}s: {1}")]
    EmbeddedSocketTimeout(u64, String),
    #[error("embedded postgres initdb failed: {0}")]
    EmbeddedInitDbFailed(String),
    #[error("missing database url: set AX_DATABASE_URL or provide explicit url")]
    MissingDatabaseUrl,
}

/// 嵌入式 PG 进程句柄，随 backend Drop 时优雅终止。
///
/// 持有 `pg_ctl` 路径 + data dir + 进程句柄（Mutex 保证单次 terminate）。
#[derive(Debug)]
struct EmbeddedPgHandle {
    /// `pg_ctl` 可执行文件路径（用于优雅 stop）。
    pg_ctl: PathBuf,
    /// 自包含 bundle 的 LD_LIBRARY_PATH（runtimelibs:pkglibdir·pg_ctl stop 同样需要）。
    ld_library_path: String,
    /// PG data 目录（pg_ctl stop -D <data_dir>）。
    data_dir: PathBuf,
    /// postgres 子进程句柄（仅用于 fallback kill）。
    child: Mutex<Option<Child>>,
}

impl EmbeddedPgHandle {
    /// 优雅终止嵌入式 PG：先 pg_ctl stop -m fast，失败再 kill child。
    fn terminate(&self) {
        // 1. pg_ctl stop -m fast（允许当前事务完成后立即关）
        let stop_result = std::process::Command::new(&self.pg_ctl)
            .env("LD_LIBRARY_PATH", &self.ld_library_path)
            .args([
                "stop",
                "-D",
                &self.data_dir.to_string_lossy(),
                "-m",
                "fast",
                "-w",  // 等待 postgres 实际退出
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();

        match stop_result {
            Ok(s) if s.success() => {
                tracing::info!("[embedded-pg] pg_ctl stop -m fast succeeded");
            }
            other => {
                tracing::warn!(
                    "[embedded-pg] pg_ctl stop failed ({:?}), falling back to kill",
                    other
                );
                // 2. Fallback: kill child process
                if let Ok(mut guard) = self.child.lock() {
                    if let Some(ref mut child) = *guard {
                        let _ = child.kill();
                        let _ = child.wait();
                        tracing::info!("[embedded-pg] child process killed");
                    }
                    *guard = None;
                }
            }
        }
    }
}

impl Drop for EmbeddedPgHandle {
    fn drop(&mut self) {
        self.terminate();
    }
}

/// pgvector 记忆后端。持有连接池，负责 schema 初始化和 CRUD。
///
/// CRUD 方法（store/recall/delete）在 WP-F.1 的后续子步骤中添加；
/// 本文件只负责连接管理和 schema 初始化。
#[derive(Debug)]
pub struct PgMemoryBackend {
    pub(crate) pool: PgPool,
    /// 嵌入式 PG 进程句柄，仅 connect_embedded 路径持有；external 路径为 None。
    _embedded: Option<Arc<EmbeddedPgHandle>>,
}

impl PgMemoryBackend {
    /// 连接外部 PG 实例。`database_url` 格式：`postgres://user:pass@host:port/db`。
    ///
    /// 建立连接池（min=1, max=5）后立即 ping（`SELECT 1`）确认连通。
    pub async fn connect_external(database_url: &str) -> Result<Self, PgBackendError> {
        let pool = PgPoolOptions::new()
            .min_connections(1)
            .max_connections(5)
            .connect(database_url)
            .await?;
        // 快速连通性检查
        sqlx::query("SELECT 1").execute(&pool).await?;
        Ok(Self { pool, _embedded: None })
    }

    /// 连接嵌入式本地 PG（随 agentx 二进制封装，WP-F.2）。
    ///
    /// # 执行流程
    ///
    /// 1. **降级路径**（开发/测试）：若 `AX_DATABASE_URL` 存在，直接 connect_external。
    /// 2. 定位包内 PG 二进制：`home/runtime/pg/bin/{initdb,postgres,pg_ctl}`；缺失时给出
    ///    清晰指引（运行 `scripts/package-pg-runtime.sh` 打包）。
    /// 3. `initdb`：初始化 `home/data/pgvector-db/`（幂等：已有 `PG_VERSION` 文件则跳过）。
    /// 4. 创建 unix socket 目录 `home/run/pg/`（`mkdir -p`）。
    /// 5. `postgres` spawn：不监听 TCP（`-c listen_addresses=''`），unix socket 在
    ///    `home/run/pg/`，以后台方式运行。
    /// 6. 轮询等 socket 文件就绪（最多 10s，指数退避）。
    /// 7. 连接 `postgres` 数据库，`CREATE DATABASE agentx_mem`（IF NOT EXISTS），
    ///    再连 `agentx_mem`，`ensure_schema(384)`。
    /// 8. 返回 `PgMemoryBackend`，持有 `EmbeddedPgHandle`（Drop 时优雅 stop）。
    ///
    /// `home` 是 agentx home 目录（二进制打包 + 数据目录根）。
    pub async fn connect_embedded(home: &Path) -> Result<Self, PgBackendError> {
        // ─── 降级路径（开发/测试有外部 PG） ─────────────────────────────────────
        if let Ok(url) = std::env::var("AX_DATABASE_URL") {
            tracing::info!(
                "[embedded-pg] AX_DATABASE_URL set, using external PG: {}",
                url
            );
            return Self::connect_external(&url).await;
        }

        // ─── 1. 定位包内二进制（自包含 bundle·保留编译期 usr/ 树）─────────────────
        // assemble_embedded_pg.sh 产物布局：
        //   runtime/pg/usr/lib/postgresql/<maj>/bin/{initdb,postgres,pg_ctl,psql}
        //   runtime/pg/usr/lib/postgresql/<maj>/lib/*.so (pkglibdir·含 vector.so)
        //   runtime/pg/usr/share/postgresql/<maj>/*       (bki/timezone/extension)
        //   runtime/pg/runtimelibs/*.so                   (自带运行时库·libpq/libxml2 等)
        // postgres/initdb 的 share/pkglibdir 走编译期相对偏移从二进制实际位置算回 usr/ 树，
        // 无需 -L/软链；运行时库经 LD_LIBRARY_PATH 注入。
        let pg_root = home.join("runtime/pg");
        let (bin_dir, pkglib_dir) =
            locate_embedded_pg_dirs(&pg_root).ok_or_else(|| {
                PgBackendError::EmbeddedBinaryMissing(format!(
                    "cannot find embedded PG under `{}/usr/lib/postgresql/<maj>/bin`; \
                     run `deploy/embedded-pg/assemble_embedded_pg.sh <home>` on the build host \
                     and ensure `runtime/pg/` is included in the release tarball/ISO.\n\
                     Alternatively set AX_DATABASE_URL to use an external PG instance.",
                    pg_root.display()
                ))
            })?;
        let initdb_bin   = bin_dir.join("initdb");
        let postgres_bin = bin_dir.join("postgres");
        let pg_ctl_bin   = bin_dir.join("pg_ctl");

        for (name, path) in [("initdb", &initdb_bin), ("postgres", &postgres_bin), ("pg_ctl", &pg_ctl_bin)] {
            if !path.exists() {
                return Err(PgBackendError::EmbeddedBinaryMissing(format!(
                    "cannot find `{}` at `{}`; re-run assemble_embedded_pg.sh.",
                    name,
                    path.display()
                )));
            }
        }

        // 自带运行时库路径：runtimelibs（libpq/libxml2 等）+ pkglibdir（vector.so 依赖）。
        // 拼接进程已有 LD_LIBRARY_PATH（开发/外部环境兜底，不覆盖）。
        let runtimelibs = pg_root.join("runtimelibs");
        let mut ld_paths = vec![
            runtimelibs.to_string_lossy().into_owned(),
            pkglib_dir.to_string_lossy().into_owned(),
        ];
        if let Ok(existing) = std::env::var("LD_LIBRARY_PATH") {
            if !existing.is_empty() {
                ld_paths.push(existing);
            }
        }
        let ld_library_path = ld_paths.join(":");

        // ─── 2. initdb（幂等） ───────────────────────────────────────────────────
        let data_dir = home.join("data/pgvector-db");
        let pg_version_file = data_dir.join("PG_VERSION");
        if !pg_version_file.exists() {
            tracing::info!("[embedded-pg] running initdb at {}", data_dir.display());
            std::fs::create_dir_all(&data_dir).map_err(|e| {
                PgBackendError::EmbeddedInitDbFailed(format!(
                    "mkdir data_dir {}: {e}", data_dir.display()
                ))
            })?;
            let output = std::process::Command::new(&initdb_bin)
                .env("LD_LIBRARY_PATH", &ld_library_path)
                .args([
                    "-D", &data_dir.to_string_lossy(),
                    "--username=postgres",
                    "--auth=trust",  // unix socket 单 agent 独占，trust 够用
                    "--encoding=UTF8",
                    "--locale=C",    // 简化排序，避免 locale 依赖
                ])
                .output()
                .map_err(|e| PgBackendError::EmbeddedInitDbFailed(
                    format!("spawn initdb: {e}")
                ))?;
            if !output.status.success() {
                return Err(PgBackendError::EmbeddedInitDbFailed(format!(
                    "initdb exited {}: {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr)
                )));
            }
            tracing::info!("[embedded-pg] initdb completed");
        } else {
            tracing::info!("[embedded-pg] data dir exists, skipping initdb");
        }

        // ─── 3. 创建 unix socket 目录 ───────────────────────────────────────────
        let socket_dir = home.join("run/pg");
        std::fs::create_dir_all(&socket_dir).map_err(|e| {
            PgBackendError::EmbeddedSpawnFailed(format!(
                "mkdir socket_dir {}: {e}", socket_dir.display()
            ))
        })?;

        // ─── 3.5 复用/收养已在跑的实例（多调用点幂等安全）────────────────────────
        // a) 本进程已有活句柄（registry upgrade 成功）→ 共享同一实例，不再 spawn。
        // b) socket 已可连（如 daemon 被 kill 后残留的 postgres）→ 收养连接，
        //    不持 stop 句柄（属主不是本进程，Drop 停库会波及真正的属主）。
        let socket_file = socket_dir.join(".s.PGSQL.5432");
        if let Some(handle) = embedded_pg_registry()
            .lock()
            .unwrap()
            .get(&data_dir)
            .and_then(|w| w.upgrade())
        {
            tracing::info!("[embedded-pg] reusing in-process instance (registry hit)");
            return Self::connect_agentx_mem(&socket_dir, Some(handle)).await;
        }
        if socket_file.exists() {
            match Self::connect_agentx_mem(&socket_dir, None).await {
                Ok(backend) => {
                    tracing::info!(
                        "[embedded-pg] adopted already-running postgres (no stop ownership)"
                    );
                    return Ok(backend);
                }
                Err(e) => {
                    tracing::warn!(
                        "[embedded-pg] socket exists but not connectable ({e}); spawning fresh"
                    );
                }
            }
        }

        // ─── 4. spawn postgres ──────────────────────────────────────────────────
        //
        // 关键参数说明：
        //   -D <data_dir>          — 数据目录
        //   -k <socket_dir>        — unix socket 目录
        //   -c listen_addresses='' — 不监听 TCP（单 agent 独占，安全）
        //   -c logging_collector=off — 日志直接到 stderr（由 daemon 捕获）
        //   -c log_destination=stderr
        //
        // 以后台子进程方式运行；Child 句柄传入 EmbeddedPgHandle 用于 fallback kill。
        tracing::info!("[embedded-pg] spawning postgres at {}", postgres_bin.display());
        let child = std::process::Command::new(&postgres_bin)
            .env("LD_LIBRARY_PATH", &ld_library_path)
            .args([
                "-D", &data_dir.to_string_lossy(),
                "-k", &socket_dir.to_string_lossy(),
                "-c", "listen_addresses=",
                "-c", "logging_collector=off",
                "-c", "log_destination=stderr",
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::inherit())  // postgres 日志 → daemon stderr
            .spawn()
            .map_err(|e| PgBackendError::EmbeddedSpawnFailed(
                format!("spawn postgres: {e}")
            ))?;

        // 记录进程 PID 供诊断
        tracing::info!("[embedded-pg] postgres spawned (pid={})", child.id());

        let handle = Arc::new(EmbeddedPgHandle {
            pg_ctl:   pg_ctl_bin,
            ld_library_path: ld_library_path.clone(),
            data_dir: data_dir.clone(),
            child:    Mutex::new(Some(child)),
        });

        // 注册 Weak：后续 connect_embedded 调用点 upgrade 共享本实例（见 registry 注释）。
        embedded_pg_registry()
            .lock()
            .unwrap()
            .insert(data_dir.clone(), Arc::downgrade(&handle));

        // ─── 5. 等待 unix socket 就绪（最多 10s，指数退避）────────────────────
        //
        // pgvector 建好 initdb 后，postgres 启动约需 0.5-1s；
        // socket 文件路径格式：`<socket_dir>/.s.PGSQL.5432`（已在 3.5 计算）。
        let max_wait_secs: u64 = 10;
        let mut waited_ms: u64 = 0;
        let mut delay_ms: u64 = 50;
        loop {
            if socket_file.exists() {
                tracing::info!(
                    "[embedded-pg] socket ready after ~{}ms",
                    waited_ms
                );
                break;
            }
            if waited_ms >= max_wait_secs * 1000 {
                // postgres 未就绪，终止子进程，返回超时错误
                handle.terminate();
                return Err(PgBackendError::EmbeddedSocketTimeout(
                    max_wait_secs,
                    format!("socket {} not found", socket_file.display()),
                ));
            }
            tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
            waited_ms += delay_ms;
            delay_ms = (delay_ms * 2).min(500);  // 指数退避，上限 500ms
        }

        // ─── 6. 连接并确保数据库 + schema 存在 ─────────────────────────────────
        let backend = Self::connect_agentx_mem(&socket_dir, Some(handle)).await?;
        tracing::info!("[embedded-pg] ready (unix socket: {})", socket_dir.display());
        Ok(backend)
    }

    /// 连接已就绪的嵌入式 PG（unix socket）：确保 `agentx_mem` 库存在 → 建池 → ensure_schema(384)。
    ///
    /// `handle`：`Some` = 调用方共享 stop 所有权（spawn / registry 路径）；
    /// `None` = 收养外部已在跑的实例（不持 stop 权，避免误杀其他属主）。
    ///
    /// unix socket 连接用 `PgConnectOptions::socket(dir)` 直接指定 socket 目录，
    /// 不走 URL（URL host= 里未编码的绝对路径斜杠会被 sqlx 解析成空 host → "empty host"）。
    async fn connect_agentx_mem(
        socket_dir: &Path,
        handle: Option<Arc<EmbeddedPgHandle>>,
    ) -> Result<Self, PgBackendError> {
        use sqlx::postgres::PgConnectOptions;

        // 连接 postgres 库（maintenance DB）
        let maint_opts = PgConnectOptions::new()
            .socket(socket_dir)
            .username("postgres")
            .database("postgres");
        let maint_pool = PgPoolOptions::new()
            .max_connections(2)
            .connect_with(maint_opts)
            .await
            .map_err(|e| {
                PgBackendError::EmbeddedSpawnFailed(format!("connect to maintenance DB: {e}"))
            })?;

        // CREATE DATABASE agentx_mem（先查再建；CREATE DATABASE 不能在事务中运行）
        let db_exists: (bool,) = sqlx::query_as(
            "SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname = 'agentx_mem')",
        )
        .fetch_one(&maint_pool)
        .await
        .map_err(|e| PgBackendError::EmbeddedSpawnFailed(format!("check DB existence: {e}")))?;
        if !db_exists.0 {
            tracing::info!("[embedded-pg] creating database agentx_mem");
            sqlx::query("CREATE DATABASE agentx_mem")
                .execute(&maint_pool)
                .await
                .map_err(|e| {
                    PgBackendError::EmbeddedSpawnFailed(format!(
                        "CREATE DATABASE agentx_mem: {e}"
                    ))
                })?;
        }
        maint_pool.close().await;

        // 连接目标库 agentx_mem（同 socket 直连）
        let db_opts = PgConnectOptions::new()
            .socket(socket_dir)
            .username("postgres")
            .database("agentx_mem");
        let pool = PgPoolOptions::new()
            .min_connections(1)
            .max_connections(5)
            .connect_with(db_opts)
            .await
            .map_err(|e| {
                PgBackendError::EmbeddedSpawnFailed(format!("connect to agentx_mem: {e}"))
            })?;

        // 快速连通性检查
        sqlx::query("SELECT 1").execute(&pool).await.map_err(|e| {
            PgBackendError::EmbeddedSpawnFailed(format!("ping agentx_mem: {e}"))
        })?;

        let backend = Self {
            pool,
            _embedded: handle,
        };

        // 初始化 schema（幂等）
        backend.ensure_schema(384).await?;

        Ok(backend)
    }

    /// 初始化（或升级）memory_entries 表和向量索引。幂等，可在每次启动时调用。
    ///
    /// `dim`：向量维度，必须与 embedding provider 一致（默认 384）。
    ///
    /// # 注意
    /// - HNSW 索引（`vector_cosine_ops`）在创建时如果表已有数据会自动构建；
    ///   空表时立即创建无需等数据（优于 ivfflat 需要最少行数）。
    /// - 向量列类型 `vector(dim)` 在 pgvector 中是固定维度的，与存入维度不一致的行
    ///   会被 PG 拒绝（类型错误），由调用方保证维度一致。
    pub async fn ensure_schema(&self, dim: usize) -> Result<(), PgBackendError> {
        // 用 pg advisory lock 串行化并发 schema 初始化（避免并发 CREATE TABLE
        // 时 pg_type 目录竞争导致 duplicate key on pg_type_typname_nsp_index）。
        // lock key = 固定常量，仅在 ensure_schema 期间持有，函数返回即释放。
        const SCHEMA_LOCK_KEY: i64 = 0x61677874_6d656d00_u64 as i64; // "agxtmem\0"
        sqlx::query("SELECT pg_advisory_lock($1)")
            .bind(SCHEMA_LOCK_KEY)
            .execute(&self.pool)
            .await
            .map_err(|e| PgBackendError::Schema(format!("pg_advisory_lock: {e}")))?;

        let result = self.ensure_schema_inner(dim).await;

        // 无论成功或失败都释放锁
        let _ = sqlx::query("SELECT pg_advisory_unlock($1)")
            .bind(SCHEMA_LOCK_KEY)
            .execute(&self.pool)
            .await;

        result
    }

    async fn ensure_schema_inner(&self, dim: usize) -> Result<(), PgBackendError> {
        // 1. 安装 pgvector 扩展
        sqlx::query("CREATE EXTENSION IF NOT EXISTS vector")
            .execute(&self.pool)
            .await
            .map_err(|e| PgBackendError::Schema(format!("CREATE EXTENSION vector: {e}")))?;

        // 2. 创建 memory_entries 表
        //    字段与 §4.4 对齐，额外加 key TEXT（来自 MemoryEntry.key）和
        //    kind TEXT（对应 MemoryType 的 snake_case 名，如 "episodic"）。
        //    embedding vector(dim) 维度在建表时固定；如果 dim 发生变化需迁移。
        let create_table_sql = format!(
            r#"
            CREATE TABLE IF NOT EXISTS memory_entries (
                id          UUID        PRIMARY KEY,
                agent_id    TEXT        NOT NULL,
                kind        TEXT        NOT NULL,
                key         TEXT        NOT NULL DEFAULT '',
                content     TEXT        NOT NULL,
                embedding   vector({dim}),
                importance  REAL,
                created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                metadata    JSONB       NOT NULL DEFAULT '{{}}'
            )
            "#
        );
        sqlx::query(&create_table_sql)
            .execute(&self.pool)
            .await
            .map_err(|e| PgBackendError::Schema(format!("CREATE TABLE memory_entries: {e}")))?;

        // 3. agent_id 普通索引（所有查询都按 agent_id 过滤）
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_memory_entries_agent_id \
             ON memory_entries (agent_id)",
        )
        .execute(&self.pool)
        .await
        .map_err(|e| {
            PgBackendError::Schema(format!("CREATE INDEX idx_memory_entries_agent_id: {e}"))
        })?;

        // 4. HNSW 向量索引（cosine 距离；hnsw 支持空表建索引，优于 ivfflat）
        //    注：IF NOT EXISTS 在 pgvector 0.6+ / pg 14+ 支持；
        //    若 pgvector 版本较旧，此处改为先 DROP 再 CREATE 或忽略 already-exists 错误。
        let hnsw_sql = format!(
            "CREATE INDEX IF NOT EXISTS idx_memory_entries_embedding_hnsw \
             ON memory_entries \
             USING hnsw (embedding vector_cosine_ops)"
        );
        // 注意：pgvector hnsw 需要表上只有 NOT NULL 的 embedding 行才会被索引；
        // NULL embedding（无向量的行）自动排除，不影响普通 keyword 查询。
        sqlx::query(&hnsw_sql)
            .execute(&self.pool)
            .await
            .map_err(|e| {
                PgBackendError::Schema(format!(
                    "CREATE INDEX idx_memory_entries_embedding_hnsw: {e}"
                ))
            })?;

        // 5. skill_embeddings 表（D-1：SkillEntity 向量检索·缺口 5 闭合·D-6 两 store 合一）
        //    skill_id 与 skills/extracted_skills.json 的 SkillEntity.skill_id 对齐；
        //    embedding vector(dim) 与 memory_entries 同维（默认 384）；
        //    function 记录提取该 skill 的职能（自学习技能职能隔离用）；
        //    entity_json 存完整 SkillEntity（D-6：pg 作主 store·json 文件降级为 fallback）。
        let skill_embeddings_sql = format!(
            r#"
            CREATE TABLE IF NOT EXISTS skill_embeddings (
                skill_id    TEXT        PRIMARY KEY,
                embedding   vector({dim}) NOT NULL,
                function    TEXT,
                entity_json TEXT        NOT NULL,
                updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
            )
            "#
        );
        sqlx::query(&skill_embeddings_sql)
            .execute(&self.pool)
            .await
            .map_err(|e| PgBackendError::Schema(format!("CREATE TABLE skill_embeddings: {e}")))?;

        // D-6：旧表可能缺 entity_json 列·幂等补列（IF NOT EXISTS·PG 9.6+）。
        let add_entity_json = "ALTER TABLE skill_embeddings ADD COLUMN IF NOT EXISTS entity_json TEXT";
        sqlx::query(add_entity_json)
            .execute(&self.pool)
            .await
            .map_err(|e| PgBackendError::Schema(format!("ALTER TABLE skill_embeddings ADD entity_json: {e}")))?;

        // 6. skill_embeddings HNSW 向量索引（cosine 距离·与 memory_entries 同策略）
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_skill_embeddings_embedding_hnsw \
             ON skill_embeddings \
             USING hnsw (embedding vector_cosine_ops)",
        )
        .execute(&self.pool)
        .await
        .map_err(|e| {
            PgBackendError::Schema(format!(
                "CREATE INDEX idx_skill_embeddings_embedding_hnsw: {e}"
            ))
        })?;

        Ok(())
    }

    /// 返回内部连接池。
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    // ─── CRUD ────────────────────────────────────────────────────────────────

    /// 把一条 `MemoryEntry` 写入 memory_entries 表。
    ///
    /// - 如果 `entry.semantic_vector` 非空，写 embedding 列（pgvector）。
    /// - 向量维度必须与建表时的 `dim` 一致，否则 PG 会返回类型错误。
    /// - 幂等：ON CONFLICT (id) DO UPDATE 更新 content / embedding / metadata。
    ///
    /// # 向量编码
    /// pgvector 接受文本 '[f1,f2,...]' 格式并通过 `::vector` 隐式转换，
    /// 避免使用 pgvector crate（其 sqlx feature 要求 sqlx 0.9，与本仓库 0.8 冲突）。
    pub async fn store_entry(
        &self,
        agent_id: &str,
        entry: &crate::memory::MemoryEntry,
    ) -> Result<(), PgBackendError> {
        let id = uuid::Uuid::parse_str(
            entry.entry_id.trim_start_matches("mem-"),
        )
        .unwrap_or_else(|_| uuid::Uuid::new_v4());

        let kind = format!("{:?}", entry.memory_type).to_lowercase();
        let importance: Option<f64> = entry
            .metadata
            .get("importance")
            .and_then(|v| v.parse().ok());
        let metadata = serde_json::to_value(&entry.metadata)
            .unwrap_or(serde_json::Value::Object(serde_json::Map::new()));

        if let Some(vec) = &entry.semantic_vector {
            // 向量编码为 pgvector 文本格式：'[f1,f2,...]'。
            // 通过 SQL 中的 $6::vector 显式转换，无需 pgvector crate 的 sqlx feature。
            let vec_text = vec_to_pgvector_text(vec);
            sqlx::query(
                r#"
                INSERT INTO memory_entries
                    (id, agent_id, kind, key, content, embedding, importance, created_at, metadata)
                VALUES
                    ($1, $2, $3, $4, $5, $6::vector, $7, $8, $9)
                ON CONFLICT (id) DO UPDATE
                    SET content    = EXCLUDED.content,
                        embedding  = EXCLUDED.embedding,
                        importance = EXCLUDED.importance,
                        metadata   = EXCLUDED.metadata
                "#,
            )
            .bind(id)
            .bind(agent_id)
            .bind(&kind)
            .bind(&entry.key)
            .bind(&entry.content)
            .bind(&vec_text)
            .bind(importance)
            .bind(entry.created_at)
            .bind(&metadata)
            .execute(&self.pool)
            .await?;
        } else {
            sqlx::query(
                r#"
                INSERT INTO memory_entries
                    (id, agent_id, kind, key, content, embedding, importance, created_at, metadata)
                VALUES
                    ($1, $2, $3, $4, $5, NULL, $6, $7, $8)
                ON CONFLICT (id) DO UPDATE
                    SET content    = EXCLUDED.content,
                        importance = EXCLUDED.importance,
                        metadata   = EXCLUDED.metadata
                "#,
            )
            .bind(id)
            .bind(agent_id)
            .bind(&kind)
            .bind(&entry.key)
            .bind(&entry.content)
            .bind(importance)
            .bind(entry.created_at)
            .bind(&metadata)
            .execute(&self.pool)
            .await?;
        }

        Ok(())
    }

    /// ANN 向量检索：按 cosine 距离找 top_k 条最近邻。
    ///
    /// - 按 `agent_id` 隔离（每个 agent 只查自己的记忆）。
    /// - 跳过 embedding 为 NULL 的行（仅有关键字记录的旧行）。
    /// - 返回 (entry_id_str, similarity)，其中 similarity = 1 - cosine_distance（距离 [0,2]→相似度 [-1,1]）。
    ///
    /// 向量用文本协议传入，通过 `$1::vector` 显式转换（避开 pgvector crate sqlx feature）。
    pub async fn recall_by_vector(
        &self,
        agent_id: &str,
        query_vec: &[f32],
        top_k: usize,
    ) -> Result<Vec<(String, f32)>, PgBackendError> {
        let vec_text = vec_to_pgvector_text(query_vec);
        let limit = top_k.max(1) as i64;

        // pgvector <=> 是 cosine 距离（0=完全相同，2=完全相反）。
        let rows: Vec<(uuid::Uuid, f64)> = sqlx::query_as(
            r#"
            SELECT id, (embedding <=> $1::vector)::float8 AS distance
            FROM memory_entries
            WHERE agent_id = $2
              AND embedding IS NOT NULL
            ORDER BY embedding <=> $1::vector
            LIMIT $3
            "#,
        )
        .bind(&vec_text)
        .bind(agent_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;

        let results = rows
            .into_iter()
            .map(|(id, dist)| {
                // cosine similarity = 1 - cosine distance（pgvector 距离 [0,2]）
                let sim = (1.0 - dist as f32).clamp(-1.0, 1.0);
                (format!("mem-{}", id), sim)
            })
            .collect();

        Ok(results)
    }

    /// 按 agent_id 拉取全部 entry（分页，offset+limit）。用于同步 / 导出场景。
    pub async fn list_entries_by_agent(
        &self,
        agent_id: &str,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<PgMemoryRow>, PgBackendError> {
        let rows: Vec<PgMemoryRow> = sqlx::query_as(
            r#"
            SELECT id, agent_id, kind, key, content, importance, created_at, metadata
            FROM memory_entries
            WHERE agent_id = $1
            ORDER BY created_at DESC
            LIMIT $2 OFFSET $3
            "#,
        )
        .bind(agent_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// 删除指定 entry（按 entry_id 字符串，含 "mem-" 前缀）。
    pub async fn delete_entry(
        &self,
        entry_id: &str,
    ) -> Result<(), PgBackendError> {
        let id = uuid::Uuid::parse_str(entry_id.trim_start_matches("mem-"))
            .map_err(|e| PgBackendError::Schema(format!("invalid entry_id {entry_id}: {e}")))?;
        sqlx::query("DELETE FROM memory_entries WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // ─── Skill CRUD（D-6 两 store 合一·pg 作主 store） ────────────────────────

    /// D-6：upsert 一条 SkillEntity + 其 embedding 到 pg（entity_json 存完整序列化）。
    ///
    /// 幂等：ON CONFLICT (skill_id) DO UPDATE 更新 embedding/function/entity_json/updated_at。
    /// `embedding` 维度必须与建表 dim 一致（默认 384）·空 vec 拒（NOT NULL 约束）。
    pub async fn upsert_skill(
        &self,
        skill_id: &str,
        embedding: &[f32],
        function: Option<&str>,
        entity_json: &str,
    ) -> Result<(), PgBackendError> {
        if embedding.is_empty() {
            return Err(PgBackendError::Schema(
                "upsert_skill: embedding must be non-empty (NOT NULL constraint)".to_string(),
            ));
        }
        let vec_text = vec_to_pgvector_text(embedding);
        sqlx::query(
            r#"
            INSERT INTO skill_embeddings (skill_id, embedding, function, entity_json, updated_at)
            VALUES ($1, $2::vector, $3, $4, NOW())
            ON CONFLICT (skill_id) DO UPDATE
            SET embedding = EXCLUDED.embedding,
                function = EXCLUDED.function,
                entity_json = EXCLUDED.entity_json,
                updated_at = NOW()
            "#,
        )
        .bind(skill_id)
        .bind(&vec_text)
        .bind(function)
        .bind(entity_json)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// D-6：从 pg 加载全部 SkillEntity（entity_json 反序列化）。
    /// 返回 (skill_id, entity_json, function) 三元组·调用方反序列化 entity_json。
    pub async fn load_all_skills_raw(
        &self,
    ) -> Result<Vec<(String, String, Option<String>)>, PgBackendError> {
        let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT skill_id, entity_json, function FROM skill_embeddings",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// D-6：pg 中 skill_embeddings 表的行数（用于判断是否需要从 json 回填）。
    pub async fn count_skills(&self) -> Result<i64, PgBackendError> {
        let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM skill_embeddings")
            .fetch_one(&self.pool)
            .await?;
        Ok(count.0)
    }

    /// D-3/D-4：按 embedding 向量检索 top-k 最相似 skill（cosine 距离）。
    /// 返回 (skill_id, score, entity_json) 三元组·score = 1 - cosine_distance（::float8 强转避免 BigDecimal）。
    pub async fn search_skills_by_vector(
        &self,
        query_embedding: &[f32],
        k: i64,
    ) -> Result<Vec<(String, f64, String)>, PgBackendError> {
        if query_embedding.is_empty() {
            return Ok(Vec::new());
        }
        let vec_text = vec_to_pgvector_text(query_embedding);
        // score 用 ::float8 强转·pgvector `<=>` 返回 numeric·sqlx 0.8 无 bigdecimal feature
        // → 直接在 SQL 内转 double precision 避免类型映射问题。
        let rows: Vec<(String, f64, String)> = sqlx::query_as(
            r#"
            SELECT skill_id,
                   (1 - (embedding <=> $1::vector))::float8 AS score,
                   entity_json
            FROM skill_embeddings
            ORDER BY embedding <=> $1::vector
            LIMIT $2
            "#,
        )
        .bind(&vec_text)
        .bind(k)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }
}

/// 从 PG 查询回来的轻量记忆行（不含向量，用于列表 / 导出）。
#[derive(Debug)]
pub struct PgMemoryRow {
    pub id: uuid::Uuid,
    pub agent_id: String,
    pub kind: String,
    pub key: String,
    pub content: String,
    pub importance: Option<f64>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub metadata: serde_json::Value,
}

impl sqlx::FromRow<'_, sqlx::postgres::PgRow> for PgMemoryRow {
    fn from_row(row: &sqlx::postgres::PgRow) -> Result<Self, sqlx::Error> {
        use sqlx::Row;
        Ok(Self {
            id: row.try_get("id")?,
            agent_id: row.try_get("agent_id")?,
            kind: row.try_get("kind")?,
            key: row.try_get("key")?,
            content: row.try_get("content")?,
            importance: row.try_get("importance")?,
            created_at: row.try_get("created_at")?,
            metadata: row.try_get("metadata")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WP-F.2 嵌入式 pg 端到端：connect_embedded 全链路（定位包内 pg 二进制→initdb --locale=C→
    /// 起 postgres unix socket→连接→CREATE EXTENSION vector→ensure_schema→pgvector ANN 查询）。
    /// 需 AGENTX_EMBEDDED_PG_HOME 指向已组装 runtime/pg/ 的 home（assemble_embedded_pg.sh 产物）；
    /// 未设则 graceful skip（不标 ignore·CI 无 bundle 时跳过）。宇 Linux 真测。
    #[tokio::test]
    async fn embedded_pg_e2e_connect_schema_pgvector() {
        let home = match std::env::var("AGENTX_EMBEDDED_PG_HOME") {
            Ok(h) => std::path::PathBuf::from(h),
            Err(_) => {
                eprintln!("[embedded_pg_e2e] AGENTX_EMBEDDED_PG_HOME not set — skipping");
                return;
            }
        };
        // connect_embedded 返回 Ok 即证明:包内二进制定位+initdb+postgres 起+连接+pgvector 扩展全通。
        let backend = PgMemoryBackend::connect_embedded(&home)
            .await
            .expect("connect_embedded must succeed with assembled pg+pgvector bundle");
        backend.ensure_schema(3).await.expect("ensure_schema (vector column)");
        // pgvector ANN 查询路径(空 agent 返空)——证明 vector 类型+ <-> 距离算子可用。
        let hits = backend
            .recall_by_vector("embedded-e2e-agent", &[1.0, 2.0, 3.0], 5)
            .await
            .expect("recall_by_vector (pgvector ANN)");
        assert!(hits.is_empty(), "fresh agent should have no memories");
        eprintln!("[embedded_pg_e2e] OK: connect+initdb+postgres+pgvector+ensure_schema+recall 全链路通");
    }

    // 集成测试：需要真实 pgvector PG 实例。
    // 运行方式：DATABASE_URL=postgres://postgres:wpftest@127.0.0.1:15433/agentx_mem \
    //            cargo test -p product-agentx pg_embedded --ignored
    //
    // 单元测试部分（不需要 DB）放在下面。

    // 串行化所有修改 AX_DATABASE_URL 的测试，避免并发覆盖进程环境变量。
    static AX_DATABASE_URL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// WP-F.2：无二进制时应返回清晰的 EmbeddedBinaryMissing 错误。
    ///
    /// 使用 /tmp/agentx-test-wpf2-missing 作为 home（不含 runtime/pg/bin/），
    /// 断言返回 EmbeddedBinaryMissing 而非旧的 EmbeddedNotImplemented。
    #[test]
    fn connect_embedded_without_binaries_returns_binary_missing() {
        let _guard = AX_DATABASE_URL_LOCK.lock().unwrap();
        // 确保没有降级路径
        std::env::remove_var("AX_DATABASE_URL");
        // 使用一个肯定没有 runtime/pg/bin/ 的 home 目录
        let rt = tokio::runtime::Runtime::new().unwrap();
        let result = rt.block_on(PgMemoryBackend::connect_embedded(
            std::path::Path::new("/tmp/agentx-test-wpf2-missing"),
        ));
        assert!(
            matches!(result, Err(PgBackendError::EmbeddedBinaryMissing(_))),
            "expected EmbeddedBinaryMissing (no pg binaries at home), got: {:?}",
            result
        );
    }

    /// WP-F.2：设置 AX_DATABASE_URL 时走 external 降级路径。
    ///
    /// 不真正连接（URL 不可达），只验证路径走到了 external 连接（返回 Connection 错误，
    /// 而非 EmbeddedBinaryMissing）。
    #[test]
    fn connect_embedded_with_env_url_falls_back_to_external() {
        let _guard = AX_DATABASE_URL_LOCK.lock().unwrap();
        // 设置一个不可达的外部 PG URL（触发降级路径，连接会失败但错误类型不同）
        std::env::set_var(
            "AX_DATABASE_URL",
            "postgres://postgres:invalid@127.0.0.1:19999/agentx_test_unreachable",
        );
        let rt = tokio::runtime::Runtime::new().unwrap();
        let result = rt.block_on(PgMemoryBackend::connect_embedded(
            std::path::Path::new("/tmp/agentx-test-wpf2-missing"),
        ));
        // 降级路径 → connect_external → Connection 错误（非 EmbeddedBinaryMissing）
        assert!(
            matches!(result, Err(PgBackendError::Connection(_))),
            "expected Connection error (external fallback path), got: {:?}",
            result
        );
        // 清理
        std::env::remove_var("AX_DATABASE_URL");
    }

    /// DATABASE_URL 未设时自动跳过（graceful skip），不标 ignore。
    #[tokio::test]
    async fn integration_connect_and_schema() {
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_connect_and_schema] DATABASE_URL not set — skipping");
                return;
            }
        };
        let backend = PgMemoryBackend::connect_external(&url)
            .await
            .expect("connect_external failed");

        // ensure_schema 幂等，重复调用不出错
        backend.ensure_schema(384).await.expect("ensure_schema first pass");
        backend.ensure_schema(384).await.expect("ensure_schema second pass (idempotent)");

        // 验证表存在
        let row: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM memory_entries")
            .fetch_one(&backend.pool)
            .await
            .expect("SELECT COUNT(*) failed");
        // 新建表 count = 0 或已有数据
        let _ = row.0;
    }

    /// DATABASE_URL 未设时自动跳过（graceful skip），不标 ignore。
    #[tokio::test]
    async fn integration_ensure_schema_creates_extension_and_index() {
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_ensure_schema_creates_extension_and_index] DATABASE_URL not set — skipping");
                return;
            }
        };
        let backend = PgMemoryBackend::connect_external(&url).await.unwrap();
        backend.ensure_schema(384).await.unwrap();

        // 验证 vector extension 已装
        let row: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM pg_extension WHERE extname = 'vector'",
        )
        .fetch_one(&backend.pool)
        .await
        .unwrap();
        assert_eq!(row.0, 1, "pgvector extension should be installed");

        // 验证 HNSW 索引存在
        let row: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM pg_indexes \
             WHERE tablename='memory_entries' \
             AND indexname='idx_memory_entries_embedding_hnsw'",
        )
        .fetch_one(&backend.pool)
        .await
        .unwrap();
        assert_eq!(row.0, 1, "hnsw index should exist");
    }

    /// DATABASE_URL 未设时自动跳过（graceful skip），不标 ignore。
    #[tokio::test]
    async fn integration_store_and_recall_by_vector() {
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_store_and_recall_by_vector] DATABASE_URL not set — skipping");
                return;
            }
        };
        let backend = PgMemoryBackend::connect_external(&url).await.unwrap();
        // 用标准 dim=384（与其他测试保持一致，避免 IF NOT EXISTS 跳过重建导致列类型不匹配）
        backend.ensure_schema(384).await.unwrap();

        let agent_id = format!("test-agent-{}", uuid::Uuid::new_v4());

        // 清理可能的旧数据
        sqlx::query("DELETE FROM memory_entries WHERE agent_id = $1")
            .bind(&agent_id)
            .execute(&backend.pool)
            .await
            .unwrap();

        // 写两条 entry，一条有向量（384 维 L2 normalized），一条无向量
        let provider = crate::embedding::LocalDeterministicEmbedding::default();
        use crate::embedding::EmbeddingProvider;
        let mut entry_with_vec = crate::memory::MemoryEntry::new(
            crate::memory::MemoryType::Episodic,
            "deploy_nginx",
            "deploy nginx server on host alpha",
            "test",
        );
        entry_with_vec.semantic_vector = Some(provider.embed("deploy_nginx deploy nginx server on host alpha").unwrap());

        let entry_no_vec = crate::memory::MemoryEntry::new(
            crate::memory::MemoryType::Episodic,
            "buy_groceries",
            "milk bread butter",
            "test",
        );

        backend.store_entry(&agent_id, &entry_with_vec).await.unwrap();
        backend.store_entry(&agent_id, &entry_no_vec).await.unwrap();

        // ANN 查询 — query 向量与 entry 向量完全相同 → cosine similarity = 1.0
        let query_vec = provider.embed("deploy_nginx deploy nginx server on host alpha").unwrap();
        let results = backend
            .recall_by_vector(&agent_id, &query_vec, 5)
            .await
            .unwrap();

        assert_eq!(results.len(), 1, "only 1 entry has embedding");
        assert!(
            results[0].1 > 0.9,
            "cosine similarity should be near 1.0, got {}",
            results[0].1
        );

        // 清理
        sqlx::query("DELETE FROM memory_entries WHERE agent_id = $1")
            .bind(&agent_id)
            .execute(&backend.pool)
            .await
            .unwrap();
    }

    /// DATABASE_URL 未设时自动跳过（graceful skip），不标 ignore。
    #[tokio::test]
    async fn integration_list_and_delete_entries() {
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_list_and_delete_entries] DATABASE_URL not set — skipping");
                return;
            }
        };
        let backend = PgMemoryBackend::connect_external(&url).await.unwrap();
        backend.ensure_schema(384).await.unwrap();

        let agent_id = format!("test-list-{}", uuid::Uuid::new_v4());

        // 写 3 条
        for i in 0..3 {
            let entry = crate::memory::MemoryEntry::new(
                crate::memory::MemoryType::Semantic,
                &format!("key-{i}"),
                &format!("content {i}"),
                "test",
            );
            backend.store_entry(&agent_id, &entry).await.unwrap();
        }

        let rows = backend.list_entries_by_agent(&agent_id, 10, 0).await.unwrap();
        assert_eq!(rows.len(), 3);

        // 删除第一条
        let id_to_delete = format!("mem-{}", rows[0].id);
        backend.delete_entry(&id_to_delete).await.unwrap();

        let rows_after = backend.list_entries_by_agent(&agent_id, 10, 0).await.unwrap();
        assert_eq!(rows_after.len(), 2);

        // 清理
        sqlx::query("DELETE FROM memory_entries WHERE agent_id = $1")
            .bind(&agent_id)
            .execute(&backend.pool)
            .await
            .unwrap();
    }

    /// D-6：upsert_skill + count_skills + load_all_skills_raw round-trip。
    /// DATABASE_URL 未设时 graceful skip。
    #[tokio::test]
    async fn d6_upsert_count_load_skills_round_trip() {
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[d6_upsert_count_load_skills_round_trip] DATABASE_URL not set — skipping");
                return;
            }
        };
        let backend = PgMemoryBackend::connect_external(&url).await.unwrap();
        backend.ensure_schema(crate::embedding::DEFAULT_EMBEDDING_DIM).await.unwrap();

        let skill_id = format!("d6-skill-{}", uuid::Uuid::new_v4());
        // 清理可能的残留
        sqlx::query("DELETE FROM skill_embeddings WHERE skill_id = $1")
            .bind(&skill_id)
            .execute(&backend.pool)
            .await
            .unwrap();

        let provider = crate::embedding::LocalDeterministicEmbedding::default();
        use crate::embedding::EmbeddingProvider;
        let emb = provider.embed("deploy nginx server").unwrap();
        let entity_json = serde_json::json!({
            "skill_id": skill_id,
            "name": "deploy_nginx",
            "description": "deploy nginx server",
        })
        .to_string();

        // count before
        let before = backend.count_skills().await.unwrap();

        // upsert
        backend
            .upsert_skill(&skill_id, &emb, Some("Operations"), &entity_json)
            .await
            .expect("upsert_skill must succeed");

        // count after should increment by 1
        let after = backend.count_skills().await.unwrap();
        assert_eq!(after, before + 1, "count_skills should reflect upsert");

        // load_all_skills_raw should contain our skill
        let rows = backend.load_all_skills_raw().await.unwrap();
        let found = rows.iter().find(|(id, _, _)| id == &skill_id);
        assert!(found.is_some(), "load_all_skills_raw should include upserted skill");
        let (_, loaded_json, loaded_func) = found.unwrap();
        assert_eq!(loaded_func.as_deref(), Some("Operations"));
        let loaded: serde_json::Value = serde_json::from_str(loaded_json).unwrap();
        assert_eq!(loaded["name"], "deploy_nginx");

        // 清理
        sqlx::query("DELETE FROM skill_embeddings WHERE skill_id = $1")
            .bind(&skill_id)
            .execute(&backend.pool)
            .await
            .unwrap();
    }

    /// D-6：upsert_skill 拒绝空 embedding（NOT NULL 约束）。
    /// 不需要 DB 连接（验证在 SQL 之前的参数检查）。
    #[tokio::test]
    async fn d6_upsert_skill_rejects_empty_embedding() {
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[d6_upsert_skill_rejects_empty_embedding] DATABASE_URL not set — skipping");
                return;
            }
        };
        let backend = PgMemoryBackend::connect_external(&url).await.unwrap();
        let result = backend
            .upsert_skill("should-not-exist", &[], None, "{}")
            .await;
        assert!(
            result.is_err(),
            "upsert_skill with empty embedding must fail, got: {:?}",
            result
        );
    }

    /// D-6：search_skills_by_vector 按相似度排序返回 top-k。
    /// DATABASE_URL 未设时 graceful skip。
    #[tokio::test]
    async fn d6_search_skills_by_vector_returns_top_k() {
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[d6_search_skills_by_vector_returns_top_k] DATABASE_URL not set — skipping");
                return;
            }
        };
        let backend = PgMemoryBackend::connect_external(&url).await.unwrap();
        backend.ensure_schema(crate::embedding::DEFAULT_EMBEDDING_DIM).await.unwrap();

        let provider = crate::embedding::LocalDeterministicEmbedding::default();
        use crate::embedding::EmbeddingProvider;

        // 写两条不同主题的 skill
        let id_a = format!("d6-search-a-{}", uuid::Uuid::new_v4());
        let id_b = format!("d6-search-b-{}", uuid::Uuid::new_v4());
        for id in [&id_a, &id_b] {
            sqlx::query("DELETE FROM skill_embeddings WHERE skill_id = $1")
                .bind(id)
                .execute(&backend.pool)
                .await
                .unwrap();
        }

        let emb_a = provider.embed("deploy nginx server").unwrap();
        let emb_b = provider.embed("buy groceries milk bread").unwrap();
        let json_a = serde_json::json!({"skill_id": id_a, "name": "deploy_nginx"}).to_string();
        let json_b = serde_json::json!({"skill_id": id_b, "name": "buy_groceries"}).to_string();
        backend.upsert_skill(&id_a, &emb_a, Some("Operations"), &json_a).await.unwrap();
        backend.upsert_skill(&id_b, &emb_b, None, &json_b).await.unwrap();

        // query 与 emb_a 同主题 → 应排第一
        let query = provider.embed("deploy apache server").unwrap();
        let hits = backend.search_skills_by_vector(&query, 2).await.unwrap();
        assert!(!hits.is_empty(), "search should return results");
        let top = &hits[0];
        assert_eq!(top.0, id_a, "top-1 should be deploy_nginx skill");
        assert!(top.1 > 0.0, "score should be positive, got {}", top.1);

        // 清理
        for id in [&id_a, &id_b] {
            sqlx::query("DELETE FROM skill_embeddings WHERE skill_id = $1")
                .bind(id)
                .execute(&backend.pool)
                .await
                .unwrap();
        }
    }

    /// D-6：load_skill_store_with_pg 在 pg 未配置时回退到 json-only（返回值 ≥ 0）。
    /// 不需要 DB（保证没有 DATABASE_URL 时走 json-only 路径）。
    #[tokio::test]
    async fn d6_load_skill_store_with_pg_falls_back_to_json_without_db() {
        // 串行化：本测试修改进程级 AX_DATABASE_URL，与 connect_embedded_* 测试共享锁。
        let _guard = AX_DATABASE_URL_LOCK.lock().unwrap();
        // 临时移除 DATABASE_URL / AX_DATABASE_URL（仅本测试范围内）
        let saved_db = std::env::var("DATABASE_URL").ok();
        let saved_ax = std::env::var("AX_DATABASE_URL").ok();
        std::env::remove_var("DATABASE_URL");
        std::env::remove_var("AX_DATABASE_URL");

        // 构造一个空的 RuntimeShell（不依赖 pg）·用临时 storage_path 避免污染真实 home。
        let tmp_storage = std::env::temp_dir().join(format!("agentx-d6-fallback-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_storage).unwrap();
        let agent = crate::runtime::RuntimeShell::new(tmp_storage.clone());

        // 不应 panic·返回 usize（空 home → 0 条技能也合法）
        let n = agent.load_skill_store_with_pg().await;
        assert!(n < usize::MAX, "fallback should return finite count, got {n}");

        // 清理
        let _ = std::fs::remove_dir_all(&tmp_storage);
        // 恢复环境变量
        if let Some(v) = saved_db {
            std::env::set_var("DATABASE_URL", v);
        }
        if let Some(v) = saved_ax {
            std::env::set_var("AX_DATABASE_URL", v);
        }
    }
}
