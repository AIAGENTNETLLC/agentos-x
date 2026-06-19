//! 嵌入式 PG spawn helper（办公套件专用实例）。
//!
//! 逻辑与 product-agentx `pg_embedded` 中的 spawn 路径同源，
//! 独立一份以避免 office-suite-api 跨 daemon 依赖 product-agentx。
//!
//! # 职责分工
//! - [`spawn_embedded_postgres`]：initdb → mkdir socket_dir → spawn postgres → 等 socket 就绪
//!   → CREATE DATABASE（幂等）→ 返回 ([`EmbeddedPgHandle`], database_url)。
//!   **不应用 schema**（由调用方决定）。
//! - [`EmbeddedPgHandle`]：Drop 时通过 pg_ctl stop 优雅终止 postgres 进程。

use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Arc, Mutex};

// ─── 错误类型 ────────────────────────────────────────────────────────────────

#[derive(Debug, thiserror::Error)]
pub enum EmbeddedPgError {
    #[error("embedded postgres binary missing: {0}")]
    BinaryMissing(String),
    #[error("embedded postgres initdb failed: {0}")]
    InitDbFailed(String),
    #[error("embedded postgres spawn failed: {0}")]
    SpawnFailed(String),
    #[error("embedded postgres socket not ready after {0}s: {1}")]
    SocketTimeout(u64, String),
}

// ─── 句柄 ────────────────────────────────────────────────────────────────────

/// 嵌入式 PG 进程句柄。Drop 时优雅终止（pg_ctl stop -m fast），失败则 kill。
pub struct EmbeddedPgHandle {
    pg_ctl: PathBuf,
    data_dir: PathBuf,
    child: Mutex<Option<Child>>,
}

impl std::fmt::Debug for EmbeddedPgHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmbeddedPgHandle")
            .field("data_dir", &self.data_dir)
            .finish_non_exhaustive()
    }
}

impl EmbeddedPgHandle {
    fn terminate(&self) {
        let stop = std::process::Command::new(&self.pg_ctl)
            .args(["stop", "-D", &self.data_dir.to_string_lossy(), "-m", "fast", "-w"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        match stop {
            Ok(s) if s.success() => {
                tracing::info!("[office-embedded-pg] pg_ctl stop -m fast succeeded");
            }
            other => {
                tracing::warn!(
                    "[office-embedded-pg] pg_ctl stop failed ({:?}), falling back to kill",
                    other
                );
                if let Ok(mut guard) = self.child.lock() {
                    if let Some(ref mut c) = *guard {
                        let _ = c.kill();
                        let _ = c.wait();
                        tracing::info!("[office-embedded-pg] child process killed");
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

// ─── spawn helper ─────────────────────────────────────────────────────────────

/// 启动一个嵌入式 PG 实例。
///
/// # 参数
/// - `pg_bin_dir`：包含 `initdb` / `postgres` / `pg_ctl` 的目录（镜像烤入路径）。
/// - `data_dir`：PG 数据目录（`gocryptfs` 挂载内时 = 加密视图下的子目录）。
/// - `socket_dir`：unix socket 目录（`-k` 参数；不监听 TCP）。
/// - `db_name`：要确保存在的数据库名（幂等 CREATE DATABASE）。
///
/// # 返回
/// `(EmbeddedPgHandle, database_url)`，其中 `database_url` 格式为
/// `postgresql://postgres@/<db_name>?host=<socket_dir>`。
///
/// Handle 须持有到进程退出，提前 Drop 会停掉 postgres。
pub async fn spawn_embedded_postgres(
    pg_bin_dir: &Path,
    data_dir: &Path,
    socket_dir: &Path,
    db_name: &str,
) -> Result<(Arc<EmbeddedPgHandle>, String), EmbeddedPgError> {
    let initdb_bin = pg_bin_dir.join("initdb");
    let postgres_bin = pg_bin_dir.join("postgres");
    let pg_ctl_bin = pg_bin_dir.join("pg_ctl");

    // ─── 1. 检查二进制 ───────────────────────────────────────────────────────
    for (name, path) in [
        ("initdb", &initdb_bin),
        ("postgres", &postgres_bin),
        ("pg_ctl", &pg_ctl_bin),
    ] {
        if !path.exists() {
            return Err(EmbeddedPgError::BinaryMissing(format!(
                "cannot find `{name}` at `{}`; \
                 ensure AGENTX_PG_BIN_DIR points to the bundled pg bin directory.",
                path.display()
            )));
        }
    }

    // ─── 2. initdb（幂等：data_dir/PG_VERSION 存在则跳过）────────────────────
    let pg_version_file = data_dir.join("PG_VERSION");
    if !pg_version_file.exists() {
        tracing::info!("[office-embedded-pg] running initdb at {}", data_dir.display());
        std::fs::create_dir_all(data_dir).map_err(|e| {
            EmbeddedPgError::InitDbFailed(format!("mkdir data_dir {}: {e}", data_dir.display()))
        })?;
        let output = std::process::Command::new(&initdb_bin)
            .args([
                "-D",
                &data_dir.to_string_lossy(),
                "--username=postgres",
                "--auth=trust",
                "--encoding=UTF8",
                "--locale=C",
            ])
            .output()
            .map_err(|e| EmbeddedPgError::InitDbFailed(format!("spawn initdb: {e}")))?;
        if !output.status.success() {
            return Err(EmbeddedPgError::InitDbFailed(format!(
                "initdb exited {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        tracing::info!("[office-embedded-pg] initdb completed");
    } else {
        tracing::info!("[office-embedded-pg] data dir exists, skipping initdb");
    }

    // ─── 3. mkdir socket_dir ─────────────────────────────────────────────────
    std::fs::create_dir_all(socket_dir).map_err(|e| {
        EmbeddedPgError::SpawnFailed(format!(
            "mkdir socket_dir {}: {e}",
            socket_dir.display()
        ))
    })?;

    // ─── 4. spawn postgres ───────────────────────────────────────────────────
    tracing::info!("[office-embedded-pg] spawning postgres at {}", postgres_bin.display());
    let child = std::process::Command::new(&postgres_bin)
        .args([
            "-D",
            &data_dir.to_string_lossy(),
            "-k",
            &socket_dir.to_string_lossy(),
            "-c",
            "listen_addresses=",
            "-c",
            "logging_collector=off",
            "-c",
            "log_destination=stderr",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .spawn()
        .map_err(|e| EmbeddedPgError::SpawnFailed(format!("spawn postgres: {e}")))?;

    tracing::info!("[office-embedded-pg] postgres spawned (pid={})", child.id());

    let handle = Arc::new(EmbeddedPgHandle {
        pg_ctl: pg_ctl_bin,
        data_dir: data_dir.to_path_buf(),
        child: Mutex::new(Some(child)),
    });

    // ─── 5. 等待 unix socket 就绪（最多 10s，指数退避）──────────────────────
    let socket_file = socket_dir.join(".s.PGSQL.5432");
    let max_wait_secs: u64 = 10;
    let mut waited_ms: u64 = 0;
    let mut delay_ms: u64 = 50;
    loop {
        if socket_file.exists() {
            tracing::info!("[office-embedded-pg] socket ready after ~{}ms", waited_ms);
            break;
        }
        if waited_ms >= max_wait_secs * 1000 {
            handle.terminate();
            return Err(EmbeddedPgError::SocketTimeout(
                max_wait_secs,
                format!("socket {} not found", socket_file.display()),
            ));
        }
        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
        waited_ms += delay_ms;
        delay_ms = (delay_ms * 2).min(500);
    }

    // ─── 6. CREATE DATABASE（幂等）+ 构造 database_url ────────────────────────
    use sqlx::postgres::PgConnectOptions;
    use sqlx::postgres::PgPoolOptions;

    // 连 postgres maintenance DB（socket）
    let maint_opts = PgConnectOptions::new()
        .socket(socket_dir)
        .username("postgres")
        .database("postgres");
    let maint_pool = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(maint_opts)
        .await
        .map_err(|e| {
            EmbeddedPgError::SpawnFailed(format!("connect to maintenance DB: {e}"))
        })?;

    let db_exists: (bool,) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname = $1)",
    )
    .bind(db_name)
    .fetch_one(&maint_pool)
    .await
    .map_err(|e| EmbeddedPgError::SpawnFailed(format!("check DB existence: {e}")))?;

    if !db_exists.0 {
        tracing::info!("[office-embedded-pg] creating database {db_name}");
        // CREATE DATABASE 不能在事务中执行
        sqlx::query(&format!("CREATE DATABASE \"{db_name}\""))
            .execute(&maint_pool)
            .await
            .map_err(|e| {
                EmbeddedPgError::SpawnFailed(format!("CREATE DATABASE {db_name}: {e}"))
            })?;
    }
    maint_pool.close().await;

    // database_url（postgresql://postgres@/<db_name>?host=<socket_dir>）
    // sqlx 连接时用 PgConnectOptions::socket() 更可靠，此 URL 供日志/人工诊断用。
    let database_url = format!(
        "postgresql://postgres@/{}?host={}",
        db_name,
        socket_dir.to_string_lossy()
    );

    tracing::info!(
        "[office-embedded-pg] ready: db={db_name} socket={}",
        socket_dir.display()
    );
    Ok((handle, database_url))
}

/// 连接已由 [`spawn_embedded_postgres`] 起好的实例，返回连接池（socket 直连）。
///
/// 调用方在拿到 handle+url 后用此函数建连接池，避免重复实现 PgConnectOptions 逻辑。
pub async fn connect_embedded_pool(
    socket_dir: &Path,
    db_name: &str,
) -> Result<sqlx::PgPool, EmbeddedPgError> {
    use sqlx::postgres::PgConnectOptions;
    use sqlx::postgres::PgPoolOptions;

    let db_opts = PgConnectOptions::new()
        .socket(socket_dir)
        .username("postgres")
        .database(db_name);
    let pool = PgPoolOptions::new()
        .min_connections(1)
        .max_connections(5)
        .connect_with(db_opts)
        .await
        .map_err(|e| EmbeddedPgError::SpawnFailed(format!("connect to {db_name}: {e}")))?;

    sqlx::query("SELECT 1")
        .execute(&pool)
        .await
        .map_err(|e| EmbeddedPgError::SpawnFailed(format!("ping {db_name}: {e}")))?;

    Ok(pool)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 二进制路径校验：给不存在路径 → EmbeddedBinaryMissing。
    #[tokio::test]
    async fn missing_binary_returns_error() {
        let result = spawn_embedded_postgres(
            Path::new("/tmp/office-pg-test-nonexistent/bin"),
            Path::new("/tmp/office-pg-data"),
            Path::new("/tmp/office-pg-run"),
            "agentx_office",
        )
        .await;
        assert!(
            matches!(result, Err(EmbeddedPgError::BinaryMissing(_))),
            "expected BinaryMissing, got: {:?}",
            result
        );
    }

    /// 端到端集成测试（gated：仅当 AGENTX_OFFICE_PG_HOME 设置时跑，否则 skip）。
    /// AGENTX_OFFICE_PG_HOME 须指向含 runtime/pg/bin/ 的目录（pg+pgvector 已打包）。
    #[tokio::test]
    async fn spawn_embedded_e2e() {
        let home = match std::env::var("AGENTX_OFFICE_PG_HOME") {
            Ok(h) => std::path::PathBuf::from(h),
            Err(_) => {
                eprintln!("[spawn_embedded_e2e] AGENTX_OFFICE_PG_HOME not set — skipping");
                return;
            }
        };
        let pg_bin_dir = home.join("runtime/pg/bin");
        let data_dir = home.join("data/office-test");
        let socket_dir = home.join("run/office-test");
        let db_name = "agentx_office_test";

        // 清理旧 data（幂等测试）
        let _ = std::fs::remove_dir_all(&data_dir);
        let _ = std::fs::remove_dir_all(&socket_dir);

        let (handle, _url) = spawn_embedded_postgres(&pg_bin_dir, &data_dir, &socket_dir, db_name)
            .await
            .expect("spawn_embedded_postgres must succeed with assembled pg bundle");

        let pool = connect_embedded_pool(&socket_dir, db_name)
            .await
            .expect("connect_embedded_pool must succeed");

        let row: (i64,) = sqlx::query_as("SELECT 1")
            .fetch_one(&pool)
            .await
            .expect("SELECT 1 must work");
        assert_eq!(row.0, 1);

        pool.close().await;
        drop(handle); // pg_ctl stop

        eprintln!("[spawn_embedded_e2e] OK");
    }
}
