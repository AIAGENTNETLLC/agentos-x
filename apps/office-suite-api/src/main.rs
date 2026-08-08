//! office-suite-api — AgentOS X 办公套件本地 API 总装壳。
//!
//! 不对外服务：默认绑 `127.0.0.1`（后续可切 unix socket）。本壳把 11 个业务 office crate
//! （ledger / fapiao / finance / approval / hr / calendar / docs / project / form / bi / mail）
//! 总装进一个进程：
//!
//! 1. **依赖**：Cargo.toml 引入全部 11 个 office crate（见 manifest）。
//! 2. **启动编排**（[`bootstrap`]）：内置 PG 连上后，依次各 store `ensure_schema`
//!    （首启幂等建各 office schema·空库出厂零数据），并把各 `register_*_capabilities`
//!    汇总进一个 [`OfficeCapabilityRegistry`]（全办公能力总目录）。
//! 3. **路由**（[`office_router`]）：`/health`（含各 schema 就绪）、
//!    `/api/v1/office/capabilities`（全办公能力列表）、以及各域统一 dispatch 入口
//!    `/api/v1/office/dispatch/:capability_id`，所有业务调用前置 **gating gate**
//!    （[`GatingClient::check_allowed`] 不过则拒业务·许可证式）。
//! 4. **不对外**：默认 `127.0.0.1:18090`。
//!
//! # 启动序列（重排·fail-closed·2026-06-17）
//!
//! ```text
//! 1. 能力总目录（纯逻辑）+ InstanceContext 构造
//! 2. [若 AX_DATABASE_URL 显式设定] → 直接用该 URL 连 PG（开发/测试兜底）
//!    [否则走加密 PG 路径]：
//!      a. 读 /etc/agentx/office/license.dat        fail → backend=None·503
//!      b. 验签（pubkeys + machine anchor + time anchor） fail → backend=None·503
//!      c. 派生 data-key（EOS_AUTH_KEY）fail → backend=None·503
//!      d. init_and_mount gocryptfs vault            fail → backend=None·503
//!      e. spawn_embedded_postgres（mount_dir/office-data）fail → backend=None·503
//!      f. OfficePgBackend::connect + ensure_schema（全 office 表）
//! 3. offline license 装载 → GatingPgStore.save（Active）
//! 4. gating 客户端构造（有 pool → EosThinLayer；无 → Placeholder）
//! 5. serve
//! ```
//!
//! # 诚实标注（桩 / 缺口 / 需真机）
//! - **schema 就绪需真机**：[`bootstrap`] 的 `ensure_schema` 链路要内置 PG 起来才真跑；
//!   本机 `cargo check` / 单测不连库（注册表汇总是纯逻辑·可脱库单测）。各 store 的 DB
//!   CRUD 真验在宇上 / 集成测试。
//! - **dispatch 只到门**：统一 dispatch 入口当前只做"capability 存在性校验 + gating gate"，
//!   真正的能力 handler 调度（把请求体路由到对应 office crate service）是后续批次的事——
//!   本壳负责总装 + 能力自知 + 许可证门，**不替各 crate 实现业务执行**。
//! - **license 轮换触发器**：rotate_password 已实现（EncryptedVault::rotate_password），
//!   完整轮换触发机制（检测 license 变更 → 调 rotate）留 TODO·后续批次。
//! - **ledger / calendar / docs 无 register fn**：这 3 个 crate 是 store-only（票据 / 日历 /
//!   文档知识库），未提供 `register_*_capabilities`，只参与 schema ensure，不向能力总目录注册
//!   能力（诚实：能力总目录 = 8 个有 register fn 的 crate 之和）。

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{response::IntoResponse, routing::get, routing::post, Json, Router};
use chrono::Utc;
use serde_json::json;
use office_suite_core::{
    content_router::{ContentRouter, capability_ids as content_ids},
    EosThinLayerGatingClient, GatingClient, GatingPgStore, InstanceContext,
    OfficeCapability, OfficeCapabilityRegistry, OfficeDispatchError, OfficePgBackend,
    PlaceholderGatingClient, OFFICE_SCHEMA,
};

mod access_gate;
mod automation;
mod entitlement;
mod content_sinks;
mod hr_mcp;

/// 各 office crate 的 schema 名（启动 ensure + /health 就绪上报用·与各 crate 常量单一事实源对齐）。
/// ledger 复用 fapiao schema（票据库）；故去重后的物理 schema 列表见 [`ensured_schema_names`]。
const SCHEMA_NAMES: &[&str] = &[
    office_suite_core::OFFICE_SCHEMA, // 容器 schema
    office_ledger::FAPIAO_SCHEMA,     // fapiao（票据库·ledger 落此）
    office_approval::APPROVAL_SCHEMA,
    office_hr::HR_SCHEMA,
    office_recruiting::RECRUITING_SCHEMA,
    office_customerservice::CUSTOMERSERVICE_SCHEMA,
    office_asset::ASSET_LIBRARY_SCHEMA,
    office_governance::GOVERNANCE_SCHEMA,
    office_org::ORG_DIRECTORY_SCHEMA,
    office_calendar::CALENDAR_SCHEMA,
    office_docs::DOCS_SCHEMA,
    office_project::PROJECT_SCHEMA,
    office_form::FORM_SCHEMA,
    office_bi::BI_SCHEMA,
    office_finance::FINANCE_SCHEMA,
    office_mail::MAIL_ARCHIVE_SCHEMA,
];

/// 进程级共享状态：能力总目录 + gating 决策 + PG 后端 + 实例上下文（dispatch 用）。
#[derive(Clone)]
struct AppState {
    registry: Arc<OfficeCapabilityRegistry>,
    /// EOS 薄层 gating 客户端（启动期 offline license 落库用）。
    /// GAP-1 后 dispatch 不再用 `gating.check_allowed`——改用 `gating_decision`（三选一权益源）。
    /// 保留此字段供启动序列 + 未来在线 gating 刷新用。
    #[allow(dead_code)]
    gating: Arc<dyn GatingClient>,
    /// 内置 PG 后端（dispatch 时构造各 store 用）。有 DB 时 Some，无 DB 时 None（dispatch 返错）。
    backend: Option<Arc<OfficePgBackend>>,
    /// 实例上下文（单租户·由 AX_ORG_ID + OFFICE_INSTANCE_ID 构造）。
    instance_ctx: Arc<InstanceContext>,
    /// A-19 内容自动各归各位路由器（含已注册的各去向 sink）。
    content_router: Arc<ContentRouter>,
    /// GAP-1（2026-08-04）：启动期 gating 决策（三选一权益源）。
    /// dispatch 门优先用此决策（主路径 office_unlocked=true → Active），
    /// 不再仅依赖 EOS 薄层 gating.check_allowed（无 license 时该路径恒 Unactivated）。
    gating_decision: Arc<OfficeGatingDecision>,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    // 本机信任令牌：首启生成 $AGENTX_HOME/office_local_trust.token（不烤 ISO、不公网下发）
    match office_suite_core::ensure_local_trust_token_in_env() {
        Ok(t) => tracing::info!(
            "[office-suite-api] local trust token ready (len={}, path=$AGENTX_HOME/{})",
            t.len(),
            office_suite_core::OFFICE_LOCAL_TRUST_FILENAME
        ),
        Err(e) => tracing::warn!(
            "[office-suite-api] local trust token ensure failed: {e} — sidepath gate may deny all local callers until fixed"
        ),
    }

    // 能力总目录：纯逻辑汇总（不依赖 DB·启动即可建）。
    let registry = Arc::new(build_capability_registry().expect("build office capability registry"));
    tracing::info!(
        "[office-suite-api] capability registry assembled: {} capabilities",
        registry.len()
    );

    // 实例上下文（单租户·org_id + inst_id 从 env 读·空 org_id 时 dispatch 被拒绝）。
    let instance_ctx = Arc::new({
        let org_id = std::env::var("AX_ORG_ID")
            .unwrap_or_else(|_| "agentos-x-local".into());
        let inst_id = std::env::var("AX_IDENTITY_ID")
            .unwrap_or_else(|_| "office-suite-api".into());
        InstanceContext::new(&org_id, &inst_id).unwrap_or_else(|e| {
            tracing::warn!("[office-suite-api] InstanceContext::new failed ({e}) → fallback 占位");
            // 构造失败极罕见；退化到占位·dispatch 后续因 org_id 为空被 gating 拒（fail-closed）。
            InstanceContext::new("agentos-x-fallback", "fallback").expect("fallback ctx")
        })
    });

    // ── 启动序列（重排·fail-closed·2026-06-17）──────────────────────────────────────
    //
    // 优先检查 AX_DATABASE_URL（显式设定 = 开发/测试兜底，直接连·不起加密 PG）。
    // 未设定 → 走完整加密 PG 路径：license 验签 → data-key → vault → embedded PG。
    // 任一步 fail → backend=None + 503 fail-closed·进程不崩。
    //
    // _mounted_vault 和 _embedded_pg_handle 必须持有到进程退出（不能 drop）：
    //   - MountedVault 提前 drop → FUSE 卸载 → PG 读不到数据文件 → 崩溃
    //   - EmbeddedPgHandle 提前 drop → pg_ctl stop → 连接断开

    // 用来持有 vault / pg handle 到进程退出
    let _mounted_vault: Option<office_suite_core::MountedVault>;
    let _embedded_pg_handle: Option<Arc<office_suite_core::EmbeddedPgHandle>>;

    // GAP-1：启动期 gating 决策（三选一权益源）。AX_DATABASE_URL 兜底路径默认 Unactivated，
    // 加密 PG 路径由 encrypted_pg_startup 返回（license/office_unlocked/none）。
    let mut startup_gating_decision = OfficeGatingDecision {
        state: OfficeGatingState::Unactivated,
        source: "none",
    };

    let (maybe_pool, maybe_backend) = if let Ok(url) = std::env::var("AX_DATABASE_URL") {
        // ── 兜底路径（开发/测试） ──────────────────────────────────────────────────
        tracing::info!(
            "[office-suite-api] AX_DATABASE_URL 已设·跳过加密 PG·直接连 external PG"
        );
        _mounted_vault = None;
        _embedded_pg_handle = None;
        // 兜底路径仍评估 gating（可能本机有 license.dat 或 office_unlocked）
        startup_gating_decision = evaluate_office_gating().await;
        match bootstrap(&url).await {
            Ok(backend) => {
                tracing::info!("[office-suite-api] all office schemas ensured (external PG)");
                let pool = backend.pool().clone();
                (Some(pool), Some(Arc::new(backend)))
            }
            Err(e) => {
                tracing::error!("[office-suite-api] schema bootstrap failed: {e}");
                std::process::exit(1);
            }
        }
    } else {
        // ── 加密 PG 路径（生产） ────────────────────────────────────────────────────
        match encrypted_pg_startup().await {
            Ok((backend, pool, vault, pg_handle, gating_decision)) => {
                _mounted_vault = Some(vault);
                _embedded_pg_handle = Some(pg_handle);
                startup_gating_decision = gating_decision;
                (Some(pool), Some(Arc::new(backend)))
            }
            Err(reason) => {
                tracing::warn!(
                    "[office-suite-api] 加密 PG 启动失败·fail-closed·backend=None·503: {reason}"
                );
                _mounted_vault = None;
                _embedded_pg_handle = None;
                (None, None)
            }
        }
    };

    // ── offline license 装载（GatingPgStore.save → check_allowed Active）──────────────
    //
    // 仅在 maybe_pool 有值时运行（无库无法持久化）。
    // 失败保持 fail-closed：不崩进程，gating 维持 unactivated。
    if let Some(ref pool) = maybe_pool {
        let license_dat = Path::new("/etc/agentx/office/license.dat");
        if license_dat.exists() {
            match std::fs::read_to_string(license_dat) {
                Err(e) => tracing::warn!(
                    "[office-suite-api] 读 license.dat 失败（fail-closed）: {e}"
                ),
                Ok(license_str) => {
                    let license_str = license_str.trim().to_string();
                    let pubkeys_path = Path::new("/etc/agentx/office/license_pubkeys.json");
                    match office_suite_core::OfficePublicKeySet::load_from_json(pubkeys_path) {
                        Err(e) => tracing::warn!(
                            "[office-suite-api] pubkeys 加载失败（fail-closed）: {e}"
                        ),
                        Ok(pubkeys) => {
                            match office_suite_core::compute_machine_anchor() {
                                Err(e) => tracing::warn!(
                                    "[office-suite-api] compute_machine_anchor 失败（fail-closed）: {e}"
                                ),
                                Ok(anchor) => {
                                    let time_anchor = office_suite_core::MonotonicTimeAnchor::new(
                                        std::path::PathBuf::from("/etc/agentx/office/time.anchor"),
                                    );
                                    let floor = time_anchor.floor();
                                    let now = Utc::now();
                                    match office_suite_core::activate_from_offline_license(
                                        &license_str,
                                        &pubkeys,
                                        now,
                                        floor,
                                        &anchor,
                                        office_suite_core::OFFLINE_LICENSE_GRACE_DAYS,
                                    ) {
                                        Err(e) => tracing::warn!(
                                            "[office-suite-api] offline license 验签失败（fail-closed）: {e}"
                                        ),
                                        Ok(snapshot) => {
                                            let store = GatingPgStore::new(pool.clone());
                                            match store.save(&snapshot).await {
                                                Err(e) => tracing::warn!(
                                                    "[office-suite-api] offline license 落库失败（fail-closed）: {e}"
                                                ),
                                                Ok(()) => {
                                                    let _ = time_anchor.observe(now);
                                                    tracing::info!(
                                                        license_id = %snapshot.license_id,
                                                        plan_id = %snapshot.plan_id,
                                                        "[office-suite-api] offline license 激活成功，gating Active"
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // gating 客户端
    let gating: Arc<dyn GatingClient> = match maybe_pool {
        Some(pool) => match EosThinLayerGatingClient::from_env(pool) {
            Ok(client) => {
                tracing::info!(
                    "[office-suite-api] gating 客户端：真实 EOS 薄层客户端已启动（\
                     ROOT_EOS_URL={url}；空 base_url = 仅本地模式·\
                     无本地 license → fail-closed·端点由 backend 后填）",
                    url = kernel_config::root_eos_url().unwrap_or_default()
                );
                Arc::new(client)
            }
            Err(e) => {
                tracing::error!(
                    "[office-suite-api] EosThinLayerGatingClient 构造失败（{e}）\
                     → fallback PlaceholderGatingClient::unactivated()（fail-closed）"
                );
                Arc::new(PlaceholderGatingClient::unactivated())
            }
        },
        None => {
            tracing::warn!(
                "[office-suite-api] 无 PG 连接池 → gating fallback PlaceholderGatingClient（fail-closed）"
            );
            Arc::new(PlaceholderGatingClient::unactivated())
        }
    };

    // A-19 内容路由器：有 backend 时注册真实 sink；无 backend 时留空（dispatch 会明确返错）。
    let content_router: Arc<ContentRouter> = match maybe_backend {
        Some(ref backend) => Arc::new(content_sinks::build_content_router(
            (**backend).clone(),
            (*instance_ctx).clone(),
        )),
        None => Arc::new(ContentRouter::new()),
    };

    let state = AppState {
        registry,
        gating,
        backend: maybe_backend,
        instance_ctx,
        content_router,
        gating_decision: Arc::new(startup_gating_decision),
    };

    let bind_addr = bind_addr_from_env();
    let listener = tokio::net::TcpListener::bind(bind_addr)
        .await
        .expect("bind office-suite-api");
    tracing::info!("[office-suite-api] listening on {bind_addr} (schema={OFFICE_SCHEMA})");
    axum::serve(listener, office_router(state))
        .await
        .expect("serve office-suite-api");
}

/// 加密 PG 完整启动序列（生产路径·fail-closed · GAP-1 修复后主路径打通）。
///
/// 返回 `(OfficePgBackend, PgPool, MountedVault, EmbeddedPgHandle)`。
/// 任一步失败返回 Err(reason string)，调用方设 backend=None·503。
///
/// # GAP-1 修复（2026-08-04）：data-key 来源解耦
///
/// **data-key 永远从「机器锚 + /etc/agentx/office.key」派生**（
/// `derive_office_data_key_machine_anchor`），**不绑 license**：
/// - 主路径（树根权益 `office_unlocked=true`·无 license.dat）→ 能起库 ✅
/// - 离线路径（有 license.dat）→ 同一把 data-key → 起同一库 ✅
/// - license 到期/续费/重发 → 只影响 gating，不影响库的可解性 ✅
///
/// 解析 office-suite-api 嵌入式 PG 的 bin 目录（自愈·2026-08-05 事故修复）。
///
/// 优先级：
/// 1. AGENTX_PG_BIN_DIR 环境变量（显式覆盖）
/// 2. /opt/agentx/runtime/pg/bin（烤盘 [4pg] 软链布局）
/// 3. glob /opt/agentx/runtime/pg/usr/lib/postgresql/MAJ/bin（烤盘原始布局·无软链时自愈）
/// 4. 回退 /opt/agentx/runtime/pg/bin（保留旧行为·缺失时 spawn_embedded_postgres 给清晰报错）
///
/// 背景：原默认硬编码 /opt/agentx/runtime/pg/bin，但 assemble_embedded_pg.sh 产物布局是
/// runtime/pg/usr/lib/postgresql/MAJ/bin/（保留编译期 usr/ 树），且桌面 ISO service 不设
/// AGENTX_PG_BIN_DIR → initdb 找不到 → 503 fail-closed。此处 glob 自愈 + 烤盘软链双保险。
fn resolve_office_pg_bin_dir() -> std::path::PathBuf {
    const DEFAULT: &str = "/opt/agentx/runtime/pg/bin";

    // 1. 显式 env 覆盖
    if let Ok(v) = std::env::var("AGENTX_PG_BIN_DIR") {
        let v = v.trim();
        if !v.is_empty() {
            return std::path::PathBuf::from(v);
        }
    }
    // 2. 软链布局（烤盘 [4pg] ln -s usr/lib/postgresql/MAJ/bin → bin）
    let default_bin = std::path::PathBuf::from(DEFAULT);
    if default_bin.join("initdb").exists() {
        return default_bin;
    }
    // 3. glob 原始布局（assemble_embedded_pg.sh 产物·无软链时自愈）
    let pg_root = std::path::Path::new("/opt/agentx/runtime/pg");
    if let Ok(entries) = std::fs::read_dir(pg_root.join("usr/lib/postgresql")) {
        for e in entries.flatten() {
            let bin = e.path().join("bin");
            if bin.join("initdb").exists() {
                return bin;
            }
        }
    }
    // 4. 回退（保留旧行为·spawn_embedded_postgres 会给清晰报错）
    default_bin
}

/// **库永远能起**（只要 office.key 可读），**license 只决定 gating**（Active/Unactivated）。
/// 付费功能面随 gating 解锁，**数据导出功能面永远免费可用**（见 dispatch 门）。
///
/// 数据是用户的：到期只锁付费功能，不删数据、不锁库。
async fn encrypted_pg_startup() -> Result<
    (
        OfficePgBackend,
        sqlx::PgPool,
        office_suite_core::MountedVault,
        Arc<office_suite_core::EmbeddedPgHandle>,
        // GAP-1：返回 gating 决策供 dispatch 门使用
        OfficeGatingDecision,
    ),
    String,
> {
    // ── 步骤 1：派生 data-key（机器锚 + office.key · 与 license 无关）──────────
    let anchor = office_suite_core::compute_machine_anchor()
        .map_err(|e| format!("compute_machine_anchor 失败: {e}"))?;
    let office_key = office_suite_core::load_or_generate_office_key()
        .map_err(|e| format!("load_or_generate_office_key 失败: {e}"))?;
    let data_key =
        office_suite_core::derive_office_data_key_machine_anchor(&anchor, &office_key);
    tracing::info!("[office-suite-api] data-key 派生完成（机器锚+office.key · 主路径解耦）");

    // ── 步骤 2：挂载 gocryptfs vault ────────────────────────────────────────────
    let vault = office_suite_core::EncryptedVault::new(
        "/var/lib/agentx/office-enc",
        "/run/agentx/office-mount",
    );
    let mounted = vault
        .init_and_mount(&data_key)
        .map_err(|e| format!("gocryptfs vault 挂载失败: {e}"))?;
    tracing::info!("[office-suite-api] gocryptfs vault 已挂载");

    // ── 步骤 3：spawn embedded postgres ──────────────────────────────────────────
    // 默认 = 镜像烤入的嵌入式 PG runtime（build-iso ROOTFS_PG_DIR=/opt/agentx/runtime/pg·与 daemon 记忆 PG 共用同一套 PG binary）。
    // 路径自愈（2026-08-05 事故修复）：env > 软链布局 > glob 原始布局 > 回退，见 resolve_office_pg_bin_dir。
    let pg_bin_dir = resolve_office_pg_bin_dir();
    tracing::info!("[office-suite-api] pg_bin_dir = {}", pg_bin_dir.display());
    let pg_data_dir = mounted.mount_dir.join("office-data");
    let pg_socket_dir = std::path::PathBuf::from("/run/agentx/office-pg");

    let (pg_handle, _database_url) = office_suite_core::spawn_embedded_postgres(
        &pg_bin_dir,
        &pg_data_dir,
        &pg_socket_dir,
        "agentx_office",
    )
    .await
    .map_err(|e| format!("embedded postgres spawn 失败: {e}"))?;

    tracing::info!("[office-suite-api] embedded postgres 已就绪");

    // ── 步骤 4：连接 OfficePgBackend + ensure_schema ─────────────────────────────
    let pool = office_suite_core::connect_embedded_pool(&pg_socket_dir, "agentx_office")
        .await
        .map_err(|e| format!("connect embedded pool 失败: {e}"))?;

    // 复用 pool 直接构造 OfficePgBackend（避免二次连库）
    let backend = OfficePgBackend::from_pool(pool.clone());

    // ensure_schema（全 office 表·幂等）
    bootstrap_with_backend(&backend, &pool).await
        .map_err(|e| format!("bootstrap schema 失败: {e}"))?;

    // ── 步骤 5：评估 gating 决策（license 可选 · 不影响库已起）──────────────────
    // GAP-1 核心：库已经起来了，license 只决定付费功能面 gating。
    //   - 有 license.dat 且验签通过 → Active（付费功能开）
    //   - 有 office_unlocked=true（树根权益·主路径）→ Active（付费功能开）
    //   - 都没有 → Unactivated（付费功能锁，数据导出仍可用）
    let gating_decision = evaluate_office_gating().await;
    tracing::info!(
        "[office-suite-api] gating 决策: {:?}（付费功能面={}，数据导出永远可用）",
        gating_decision.state,
        if gating_decision.state == OfficeGatingState::Active {
            "开"
        } else {
            "锁"
        }
    );

    Ok((backend, pool, mounted, pg_handle, gating_decision))
}

/// Office gating 状态（GAP-1：库永远起，gating 只管付费功能面）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OfficeGatingState {
    /// 付费功能面已解锁（有 license.dat 验签通过，或 office_unlocked=true 主路径）。
    Active,
    /// 付费功能面锁定（无 license 且 office_unlocked=false）。
    /// 数据导出功能面仍可用（免费能力）。
    Unactivated,
}

/// Office gating 决策（GAP-1：三选一权益源 + 来源标记）。
#[derive(Debug, Clone)]
struct OfficeGatingDecision {
    state: OfficeGatingState,
    /// 权益来源：license / office_unlocked / none。
    source: &'static str,
}

/// 评估 office gating：三选一权益源（GAP-1 · GAP-4 收敛）。
///
/// 优先级：license.dat 验签 > office_unlocked 主路径 > none(Unactivated)。
/// 任一 Active 即 Active；全无则 Unactivated。
///
/// **注意**：库已经由 `encrypted_pg_startup` 起好了，本函数只决定 gating，
/// 不再起库也不删库——数据永远是用户的。
async fn evaluate_office_gating() -> OfficeGatingDecision {
    // ① license.dat 验签（离线权益凭证）
    let license_dat = Path::new("/etc/agentx/office/license.dat");
    if license_dat.exists() {
        match try_verify_offline_license().await {
            Ok(()) => {
                return OfficeGatingDecision {
                    state: OfficeGatingState::Active,
                    source: "license",
                }
            }
            Err(e) => {
                tracing::warn!(
                    "[office-suite-api] license.dat 存在但验签失败: {e}（继续走主路径判定）"
                );
            }
        }
    }

    // ② office_unlocked 主路径（树根权益·人 JWT 拉 facts 写落）
    if probe_office_unlocked_main_path().await {
        return OfficeGatingDecision {
            state: OfficeGatingState::Active,
            source: "office_unlocked",
        };
    }

    // ③ 都没有 → Unactivated（数据导出仍可用，付费功能锁）
    OfficeGatingDecision {
        state: OfficeGatingState::Unactivated,
        source: "none",
    }
}

/// 尝试验签 license.dat（离线权益凭证）。
///
/// 成功返回 Ok(())，失败返回 Err(reason)。**不抛 503**——验签失败只是 gating 降级，
/// 库已经起了，数据导出仍可用。
async fn try_verify_offline_license() -> Result<(), String> {
    let license_dat = Path::new("/etc/agentx/office/license.dat");
    let license_str = std::fs::read_to_string(license_dat)
        .map_err(|e| format!("读 license.dat 失败: {e}"))?
        .trim()
        .to_string();

    let pubkeys_path = Path::new("/etc/agentx/office/license_pubkeys.json");
    let pubkeys = office_suite_core::OfficePublicKeySet::load_from_json(pubkeys_path)
        .map_err(|e| format!("pubkeys 加载失败: {e}"))?;
    let anchor = office_suite_core::compute_machine_anchor()
        .map_err(|e| format!("compute_machine_anchor 失败: {e}"))?;
    let time_anchor = office_suite_core::MonotonicTimeAnchor::new(std::path::PathBuf::from(
        "/etc/agentx/office/time.anchor",
    ));
    let floor = time_anchor.floor();
    let now = Utc::now();
    let verified = office_suite_core::activate_from_offline_license(
        &license_str,
        &pubkeys,
        now,
        floor,
        &anchor,
        office_suite_core::OFFLINE_LICENSE_GRACE_DAYS,
    )
    .map_err(|e| format!("license 验签失败: {e}"))?;

    tracing::info!(
        "[office-suite-api] license 验签通过: license_id={}",
        verified.license_id
    );
    Ok(())
}

/// 探测 office_unlocked 主路径（树根权益）。
///
/// 读 human_session.json 的 office_unlocked 字段，或 office/unlocked.flag 存在。
/// 这是 GAP-1 主路径：无 license 但用户已付费（树根 facts 开权）。
async fn probe_office_unlocked_main_path() -> bool {
    // 读 human_session.json（agentx-api 写落）
    let home = std::env::var("AGENTX_HOME").unwrap_or_else(|_| "/opt/agentx".to_string());
    let session_path = Path::new(&home).join("human_session.json");
    if let Ok(content) = std::fs::read_to_string(&session_path) {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&content) {
            if json
                .get("office_unlocked")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                return true;
            }
        }
    }
    // 运维兜底：office/unlocked.flag
    let flag = Path::new(&home).join("office/unlocked.flag");
    if flag.is_file() {
        return true;
    }
    false
}

/// 默认绑 127.0.0.1:18090（本地·不对外）；可由 `OFFICE_SUITE_API_BIND_ADDR` 覆盖。
fn bind_addr_from_env() -> SocketAddr {
    std::env::var("OFFICE_SUITE_API_BIND_ADDR")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| "127.0.0.1:18090".parse().expect("default bind addr"))
}

/// 汇总全部办公能力进一个总目录（纯逻辑·不依赖 DB·可脱库单测）。
fn build_capability_registry(
) -> Result<OfficeCapabilityRegistry, office_suite_core::OfficeCapabilityError> {
    let mut registry = OfficeCapabilityRegistry::new();
    office_fapiao::register_fapiao_capabilities(&mut registry)?;
    office_finance::register_finance_capabilities(&mut registry)?;
    office_approval::register_approval_capabilities(&mut registry)?;
    office_hr::register_hr_capabilities(&mut registry)?;
    office_recruiting::register_recruiting_capabilities(&mut registry)?;
    office_customerservice::register_customerservice_capabilities(&mut registry)?;
    office_asset::register_asset_capabilities(&mut registry)?;
    office_governance::register_governance_capabilities(&mut registry)?;
    office_org::register_org_capabilities(&mut registry)?;
    office_project::register_project_capabilities(&mut registry)?;
    office_form::register_form_capabilities(&mut registry)?;
    office_bi::register_bi_capabilities(&mut registry)?;
    office_mail::register_mail_capabilities(&mut registry)?;
    office_ledger::register_contract_capabilities(&mut registry)?;
    office_calendar::register_calendar_capabilities(&mut registry)?;
    office_docs::register_docs_capabilities(&mut registry)?;
    office_suite_core::content_router::register_content_router_capabilities(&mut registry)?;

    // 数据导出能力域（L0 全开后全部能力均放行，free_tier 仅作元数据标记）。
    // 命名规约：`office.export.<domain>`，全部 `with_free_tier()`（保留标记供未来 L1 分档复用）。
    register_export_capabilities(&mut registry)?;

    Ok(registry)
}

/// 注册 office 数据导出能力域（元数据标记 · L0 全开后全部能力均放行）。
///
/// L0 全开（2026-08-04）：dispatch 门已移除 gating 阻断，所有能力均放行。
/// 导出能力仍标 `with_free_tier()` 作元数据（供未来 L1 分档复用），但不再有 gating 语义。
fn register_export_capabilities(
    registry: &mut OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::OfficeCapabilityCategory as C;
    let caps = [
        ("office.export.invoices", C::Fapiao, "导出全部发票数据（CSV/JSON）"),
        ("office.export.contracts", C::Contract, "导出全部合同数据（CSV/JSON）"),
        ("office.export.employees", C::Hr, "导出员工名册（CSV/JSON）"),
        ("office.export.attendance", C::Hr, "导出考勤记录（CSV/JSON）"),
        ("office.export.approvals", C::Approval, "导出审批流程历史（CSV/JSON）"),
        ("office.export.finance", C::Finance, "导出记账凭证/流水（CSV/JSON）"),
        ("office.export.tickets", C::CustomerService, "导出客服工单（CSV/JSON）"),
        ("office.export.assets", C::Asset, "导出资产清单（CSV/JSON）"),
        ("office.export.projects", C::Project, "导出项目/OKR 数据（CSV/JSON）"),
        ("office.export.documents", C::Docs, "导出文档知识库（JSON·含正文）"),
        ("office.export.calendar", C::Calendar, "导出日历会议（ICS/JSON）"),
        ("office.export.all", C::Asset, "一键导出全部 office 数据（zip·多格式）"),
    ];
    for (id, cat, desc) in caps {
        registry.register(
            OfficeCapability::new(id, cat, desc).with_free_tier(),
        )?;
    }
    Ok(())
}

/// 启动编排：用已有 database_url 连 PG → 各 store ensure_schema。
///
/// 开发/测试兜底路径（AX_DATABASE_URL 显式设定）使用此函数。
async fn bootstrap(database_url: &str) -> Result<OfficePgBackend, BootstrapError> {
    let backend = OfficePgBackend::connect(database_url).await?;
    backend.ensure_schema().await?;
    let pool = backend.pool().clone();
    let ctx = office_suite_core::InstanceContext::new("agentos-x-instance", "bootstrap")
        .map_err(|e| BootstrapError::Other(format!("instance context: {e}")))?;
    run_store_ensure_schemas(&pool, &ctx).await?;
    Ok(backend)
}

/// 用已有 backend + pool 做 schema ensure（生产加密 PG 路径）。
async fn bootstrap_with_backend(
    backend: &OfficePgBackend,
    pool: &sqlx::PgPool,
) -> Result<(), BootstrapError> {
    backend.ensure_schema().await?;
    let ctx = office_suite_core::InstanceContext::new("agentos-x-instance", "bootstrap")
        .map_err(|e| BootstrapError::Other(format!("instance context: {e}")))?;
    run_store_ensure_schemas(pool, &ctx).await
}

/// 各 office crate store ensure_schema（幂等·两条路径共用）。
async fn run_store_ensure_schemas(
    pool: &sqlx::PgPool,
    ctx: &office_suite_core::InstanceContext,
) -> Result<(), BootstrapError> {
    office_ledger::FapiaoStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("ledger.fapiao: {e}")))?;
    office_ledger::ContractStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("ledger.contract: {e}")))?;
    office_approval::ApprovalStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("approval: {e}")))?;
    office_hr::DepartmentStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("hr.department: {e}")))?;
    office_hr::PositionStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("hr.position: {e}")))?;
    office_hr::EmployeeStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("hr.employee: {e}")))?;
    office_hr::AttendanceStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("hr.attendance: {e}")))?;
    // 招聘 store ensure_schema 须按 FK 依赖顺序：job → candidate → interview / offer。
    office_recruiting::JobStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("recruiting.job: {e}")))?;
    office_recruiting::CandidateStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("recruiting.candidate: {e}")))?;
    office_recruiting::InterviewStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("recruiting.interview: {e}")))?;
    office_recruiting::OfferStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("recruiting.offer: {e}")))?;
    // 客服 store ensure_schema 须按 FK 依赖顺序：customer → ticket（SET NULL FK）→ csat / ticket_message。
    office_customerservice::CustomerStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("customerservice.customer: {e}")))?;
    office_customerservice::TicketStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("customerservice.ticket: {e}")))?;
    office_customerservice::CsatStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("customerservice.csat: {e}")))?;
    // 统一资产库 store（单表·无内部 FK 依赖）。
    office_asset::AssetStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("asset: {e}")))?;
    // 治理 store（3 表 audit_event / compliance_record / governance_policy·无内部 FK 依赖）。
    office_governance::GovernanceStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("governance: {e}")))?;
    // 组织成员 store（单表 org_member·无内部 FK 依赖）。
    office_org::OrgMemberStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("org: {e}")))?;
    office_calendar::CalendarStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("calendar: {e}")))?;
    office_docs::DocumentStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("docs.document: {e}")))?;
    office_docs::KnowledgeStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("docs.knowledge: {e}")))?;
    office_project::ProjectStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("project: {e}")))?;
    office_form::FormStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("form: {e}")))?;
    office_bi::BiStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("bi: {e}")))?;
    office_finance::FinanceStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("finance: {e}")))?;
    office_mail::MailArchiveStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| BootstrapError::Other(format!("mail_archive: {e}")))?;
    Ok(())
}

/// 启动编排错误。
#[derive(Debug, thiserror::Error)]
enum BootstrapError {
    #[error("office pg backend: {0}")]
    Pg(#[from] office_suite_core::OfficePgError),
    #[error("{0}")]
    Other(String),
}

/// 路由表：健康端点 + 能力枚举端点 + 各域统一 dispatch（gating 前置门）。
fn office_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/v1/office/capabilities", get(list_capabilities))
        .route("/api/v1/office/surface", get(office_surface_handler))
        .route("/api/v1/office/dispatch/:capability_id", post(dispatch))
        // L1 HR MCP-style tool entry (same gate + shared office_hr::dispatch)
        .route("/api/v1/office/mcp/hr/tools", get(mcp_hr_tools_list))
        .route("/api/v1/office/mcp/hr/call", post(mcp_hr_tool_call))
        .with_state(state)
}

async fn mcp_hr_tools_list() -> impl IntoResponse {
    Json(hr_mcp::tool_catalog())
}

async fn mcp_hr_tool_call(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> impl IntoResponse {
    let expected = access_gate::load_trust_token_from_env().unwrap_or_default();
    let trust = headers
        .get("x-office-trust-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let session_path = entitlement::agentx_home().join("human_session.json");
    let session_v: serde_json::Value = std::fs::read_to_string(&session_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    let l1 = access_gate::l1_keys_from_session_value(&session_v);
    let occ = access_gate::seat_occupancy_from_session(&session_v);
    let principal = body
        .get("principal_id")
        .and_then(|x| x.as_str())
        .or_else(|| session_v.get("account_id").and_then(|x| x.as_str()))
        .unwrap_or("mcp-agent")
        .to_string();
    let auth = hr_mcp::McpAuth {
        trust_token: trust,
        expected_trust_token: expected,
        l1_keys: l1,
        seat_occupancy: occ,
        caller_principal: principal,
        org_seat_package_active: access_gate::org_seat_package_active_from_session(&session_v),
        full_unlock: entitlement::full_unlock_env(),
    };
    let tool = body
        .get("tool")
        .or_else(|| body.get("name"))
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let args = body.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let backend = state.backend.as_ref().map(|b| b.as_ref());
    let out = hr_mcp::handle_hr_tool(tool, args, &auth, state.instance_ctx.as_ref(), backend).await;
    let status = if out.get("ok").and_then(|x| x.as_bool()) == Some(true) {
        StatusCode::OK
    } else if out.get("error").and_then(|x| x.as_str()) == Some("forbidden_sidepath") {
        StatusCode::FORBIDDEN
    } else if matches!(
        out.get("error").and_then(|x| x.as_str()),
        Some("l1_required") | Some("seat_exceeded")
    ) {
        StatusCode::PAYMENT_REQUIRED
    } else {
        StatusCode::BAD_REQUEST
    };
    (status, Json(out))
}

/// 物理 schema 就绪名列表（去重后·/health 上报用）。
fn ensured_schema_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = SCHEMA_NAMES.to_vec();
    names.sort_unstable();
    names.dedup();
    names
}

async fn health(State(state): State<AppState>) -> impl IntoResponse {
    Json(serde_json::json!({
        "status": "ok",
        "service": "office-suite-api",
        "schema": OFFICE_SCHEMA,
        "capability_count": state.registry.len(),
        "schemas": ensured_schema_names(),
    }))
}

/// 枚举当前已注册的全办公能力（agent 自知用）。
async fn list_capabilities(State(state): State<AppState>) -> impl IntoResponse {
    let caps: Vec<serde_json::Value> = state
        .registry
        .list()
        .iter()
        .map(|c| {
            serde_json::json!({
                "id": c.id,
                "category": c.category.as_str(),
                "description": c.description,
                "approval_required": c.approval_required,
            })
        })
        .collect();
    Json(serde_json::json!({ "capabilities": caps, "count": caps.len() }))
}


/// HTTP gating: session + G1/G2 matrix (see [`entitlement`]).
fn check_capability_entitlement(
    cap: &office_suite_core::OfficeCapability,
    state: &AppState,
) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    let gating_active = state.gating_decision.state == OfficeGatingState::Active;
    match entitlement::session_allows_capability(cap, gating_active) {
        Ok(()) => Ok(()),
        Err("office_l0_required") => Err((
            StatusCode::PAYMENT_REQUIRED,
            Json(serde_json::json!({
                "status": "entitlement_denied",
                "reason": "office_l0_required",
                "capability_id": cap.id,
                "message": "未购 Office L0 或未激活；开发环境可设 OFFICE_L0_FULL_UNLOCK=1",
            })),
        )),
        Err("office_l1_required") => Err((
            StatusCode::PAYMENT_REQUIRED,
            Json(serde_json::json!({
                "status": "entitlement_denied",
                "reason": "office_l1_required",
                "capability_id": cap.id,
                "category": cap.category.as_str(),
                "message": "该能力属 L1，需对应 office_l1 entitlement",
            })),
        )),
        Err(other) => Err((
            StatusCode::PAYMENT_REQUIRED,
            Json(serde_json::json!({
                "status": "entitlement_denied",
                "reason": other,
                "capability_id": cap.id,
            })),
        )),
    }
}

async fn office_surface_handler(State(state): State<AppState>) -> impl IntoResponse {
    let gating_active = state.gating_decision.state == OfficeGatingState::Active;
    Json(entitlement::surface_modules(gating_active))
}

/// 人会话门：须 Main 身份（GAP-4 收敛 · 2026-08-04）。
///
/// **只判 Main 身份，不再判权益**——权益判定全交给 `gating_decision`（三选一权益源）。
/// 读 `$AGENTX_HOME/human_session.json` 的 `role` 字段须为 `main`；访客 403。
///
/// 这避免了"会话门和 gating 门各判一遍权益、口径漂移"的问题（GAP-4）。
fn require_main_session_only() -> Result<(), String> {
    let home = std::env::var("AGENTX_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::var("HOME")
                .map(|h| std::path::PathBuf::from(h).join(".agentx"))
                .unwrap_or_else(|_| std::path::PathBuf::from("/opt/agentx"))
        });
    let path = home.join("human_session.json");
    if !path.exists() {
        return Err("no human session (guest default); office requires main login".into());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("read session: {e}"))?;
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("parse session: {e}"))?;
    let role = v
        .get("role")
        .and_then(|x| x.as_str())
        .unwrap_or("guest");
    if role != "main" {
        return Err("office requires main session (guest cannot use office)".into());
    }
    Ok(())
}

/// 各域统一 dispatch：路径门(trust) → Main 会话 → L0 免费 / L1+席位 → approval → crate。
///
/// PLAN 2026-08-08：
/// - **禁旁路**：无 `X-Office-Caller` + trust token → `forbidden_sidepath`（SSH 裸 curl 拒）
/// - **L0 免费**：本机信任主体不需付费 L0
/// - **L1**：须 office_l1 + 组织席位包(10) + 未超席；跨机走 MCP（非本 REST）
async fn dispatch(
    State(state): State<AppState>,
    AxumPath(capability_id): AxumPath<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> impl IntoResponse {
    // ---- 0. 路径 / 调用方信任（先于业务）----
    let expected = access_gate::load_trust_token_from_env();
    let caller_hdr = headers
        .get("x-office-caller")
        .and_then(|v| v.to_str().ok());
    let trust_hdr = headers
        .get("x-office-trust-token")
        .and_then(|v| v.to_str().ok());
    let caller = access_gate::caller_from_headers(
        caller_hdr,
        trust_hdr,
        expected.as_deref(),
    );

    // ---- 0b. 人会话门（Main）— 仍要求 main；旁路即使有 session 无 trust 也拒 ----
    if let Err(reason) = require_main_session_only() {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "status": "session_denied",
                "reason": reason,
                "capability_id": capability_id,
            })),
        )
            .into_response();
    }

    // ---- 1. 能力存在性 ----
    let cap = match state.registry.get(&capability_id) {
        Some(c) => c.clone(),
        None => {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({
                    "status": "unknown_capability",
                    "capability_id": capability_id,
                })),
            )
                .into_response();
        }
    };

    // ---- 2. 商业 + 路径门（access_gate）----
    let session_path = entitlement::agentx_home().join("human_session.json");
    let session_v: serde_json::Value = std::fs::read_to_string(&session_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    let l1_owned = access_gate::l1_keys_from_session_value(&session_v);
    let l1_refs: Vec<&str> = l1_owned.iter().map(|s| s.as_str()).collect();
    let occupancy = access_gate::seat_occupancy_from_session(&session_v);
    let principal = session_v
        .get("account_id")
        .and_then(|x| x.as_str())
        .or_else(|| session_v.get("principal_id").and_then(|x| x.as_str()))
        .or_else(|| session_v.get("email").and_then(|x| x.as_str()));
    let seat_pkg = access_gate::org_seat_package_active_from_session(&session_v);
    let is_export = cap.id.starts_with("office.export.");
    let access_req = access_gate::AccessRequest {
        caller,
        category: cap.category,
        free_tier: cap.free_tier,
        is_export,
        l1_allowed_keys: &l1_refs,
        seat_occupancy: &occupancy,
        caller_principal: principal,
        org_seat_package_active: seat_pkg,
        full_unlock: entitlement::full_unlock_env(),
    };
    if let Err(deny) = access_gate::decide_access(&access_req) {
        let code = StatusCode::from_u16(deny.http_status()).unwrap_or(StatusCode::FORBIDDEN);
        return (
            code,
            Json(serde_json::json!({
                "status": "access_denied",
                "reason": deny.as_str(),
                "capability_id": capability_id,
                "caller": format!("{:?}", caller),
                "message": match deny {
                    access_gate::GateDeny::ForbiddenSidepath =>
                        "禁止旁路/未信任调用（SSH/裸 REST）；本机主 agent 须带 X-Office-Caller: local_agent + trust token；跨机 L1 走 MCP",
                    access_gate::GateDeny::L1Required =>
                        "该能力属 L1：需 office_l1 entitlement 且组织付费席位包生效",
                    access_gate::GateDeny::SeatExceeded =>
                        "组织席位已满（付费包 10 席：人+agent）",
                    access_gate::GateDeny::SessionDenied =>
                        "会话拒绝",
                },
            })),
        )
            .into_response();
    }

    // ---- 2b. 兼容旧 entitlement 矩阵（L1 key 双检）----
    if let Err((code, body)) = check_capability_entitlement(&cap, &state) {
        return (code, body).into_response();
    }
    tracing::info!(
        "[office-dispatch] capability={} caller={:?} seat_pkg={} gating_source={}",
        capability_id,
        caller,
        seat_pkg,
        state.gating_decision.source,
    );

    // ---- 3. 解析 request body 为 JSON args ----
    let args: serde_json::Value = if body.is_empty() {
        serde_json::Value::Object(Default::default())
    } else {
        match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({
                        "status": "bad_request",
                        "reason": format!("invalid JSON body: {e}"),
                    })),
                )
                    .into_response();
            }
        }
    };

    // ---- 4. approval_required gate ----
    if cap.approval_required {
        let approved = args
            .get("human_approved")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !approved {
            return (
                StatusCode::ACCEPTED,
                Json(serde_json::json!({
                    "status": "requires_human_approval",
                    "capability_id": capability_id,
                    "message": "此能力需要人工审批确认。请在 args 中携带 human_approved: true 后重新提交。",
                    "args_received": args,
                })),
            )
                .into_response();
        }
    }

    // ---- 5. 路由到对应 office crate dispatch ----
    let backend = match &state.backend {
        Some(b) => b.as_ref(),
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(serde_json::json!({
                    "status": "no_database",
                    "reason": "office-suite-api has no database connection (no license or vault mount failed)",
                    "capability_id": capability_id,
                })),
            )
                .into_response();
        }
    };
    let ctx = state.instance_ctx.as_ref();

    let cap_id = capability_id.as_str();
    let result = dispatch_to_crate(cap_id, args, ctx, backend, &state.content_router).await;

    match result {
        Ok(value) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "status": "ok",
                "capability_id": cap_id,
                "result": value,
            })),
        )
            .into_response(),
        Err(e) => map_dispatch_error(e, cap_id).into_response(),
    }
}

/// 按 cap_id 前缀路由到对应 office crate 的 dispatch。
async fn dispatch_to_crate(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
    content_router: &ContentRouter,
) -> Result<serde_json::Value, OfficeDispatchError> {
    if cap_id.starts_with("office.approval.") {
        let out = office_approval::dispatch(cap_id, args.clone(), ctx, backend).await?;
        // BP-A3：催办额外落本地邮件档案（不阻断主路径）
        if cap_id == "office.approval.remind" {
            let to = args
                .get("notify_to")
                .or_else(|| args.get("to"))
                .and_then(|x| x.as_str())
                .unwrap_or("office-local@localhost");
            let approval_id = args
                .get("approval_id")
                .and_then(|x| x.as_str())
                .unwrap_or("unknown");
            match automation::remind_via_mail_archive(approval_id, to, ctx, backend).await {
                Ok(mail) => {
                    return Ok(serde_json::json!({
                        "approval": out,
                        "notify": mail,
                    }));
                }
                Err(e) => {
                    return Ok(serde_json::json!({
                        "approval": out,
                        "notify_error": e.to_string(),
                    }));
                }
            }
        }
        Ok(out)
    } else if cap_id.starts_with("office.bi.") {
        office_bi::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.project.") {
        office_project::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.form.") {
        let out = office_form::dispatch(cap_id, args, ctx, backend).await?;
        // P2：自动化入队后立即执行动作
        if cap_id == "office.form.dispatch_automation" {
            let exec = automation::execute_runs_from_value(&out, ctx, backend).await;
            return Ok(serde_json::json!({
                "runs": out,
                "execution": exec,
            }));
        }
        Ok(out)
    } else if cap_id.starts_with("office.hr.") {
        office_hr::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.recruiting.") {
        office_recruiting::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.customerservice.") {
        office_customerservice::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.asset.") {
        office_asset::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.governance.") {
        office_governance::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.org.") {
        office_org::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.contract.") {
        office_ledger::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.docs.") {
        office_docs::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.fapiao.") {
        office_fapiao::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.mail.") {
        office_mail::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.calendar.") {
        office_calendar::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.finance.") {
        office_finance::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.content.") {
        dispatch_content(cap_id, args, content_router).await
    } else if cap_id.starts_with("office.export.") {
        // 数据导出（L0 全开后全部放行）——数据是用户的，导出作为数据主权能力永远可用。
        dispatch_export(cap_id, ctx, backend).await
    } else {
        Err(OfficeDispatchError::UnknownCapability(cap_id.to_string()))
    }
}

/// 数据导出 dispatch（`office.export.*` · L0 全开后全部放行）。
///
/// 把用户自己的办公数据（发票/合同/员工/考勤/审批/工单/资产/项目/文档/日历）导出为 JSON。
/// **数据是用户的**——L0 全开后所有能力均放行，导出作为用户数据主权能力永远可用
///（用户未续费时 agent 仍可帮用户导出/备份数据）。
///
/// 返回结构（单域）：`{"domain": <name>, "count": N, "records": [...]}`；
/// `office.export.all`：`{"domains": {<name>: <单域结构>, …}, "total_count": N}`，
/// 某域失败时该域退为 `{"domain":…, "count":0, "records":[], "error":…}`（不中止其余域）。
async fn dispatch_export(
    cap_id: &str,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    /// 单域导出 → `{"domain", "count", "records"}`。
    async fn export_one(
        domain: &str,
        ctx: &InstanceContext,
        backend: &OfficePgBackend,
    ) -> Result<serde_json::Value, OfficeDispatchError> {
        const LIMIT: i64 = 10_000;
        let records = match domain {
            "invoices" => serde_json::to_value(
                office_ledger::FapiaoStore::new(backend.pool().clone(), ctx)
                    .list_invoices(None, LIMIT)
                    .await
                    .map_err(|e| OfficeDispatchError::Store(e.to_string()))?,
            )?,
            "contracts" => serde_json::to_value(
                office_ledger::ContractStore::new(backend.pool().clone(), ctx)
                    .list_contracts(None, LIMIT)
                    .await
                    .map_err(|e| OfficeDispatchError::Store(e.to_string()))?,
            )?,
            "employees" => serde_json::to_value(
                office_hr::EmployeeStore::new(backend.pool().clone(), ctx)
                    .list_all_employees(LIMIT)
                    .await
                    .map_err(|e| OfficeDispatchError::Store(e.to_string()))?,
            )?,
            "attendance" => serde_json::to_value(
                office_hr::AttendanceStore::new(backend.pool().clone(), ctx)
                    .list_all_attendance(LIMIT)
                    .await
                    .map_err(|e| OfficeDispatchError::Store(e.to_string()))?,
            )?,
            "approvals" => serde_json::to_value(
                office_approval::ApprovalStore::new(backend.pool().clone(), ctx)
                    .list_approvals(None, LIMIT)
                    .await
                    .map_err(|e| OfficeDispatchError::Store(e.to_string()))?,
            )?,
            "tickets" => serde_json::to_value(
                office_customerservice::TicketStore::new(backend.pool().clone(), ctx)
                    .list_tickets(None, LIMIT)
                    .await
                    .map_err(|e| OfficeDispatchError::Store(e.to_string()))?,
            )?,
            "assets" => serde_json::to_value(
                office_asset::AssetStore::new(backend.pool().clone(), ctx)
                    .list(None, None, LIMIT)
                    .await
                    .map_err(|e| OfficeDispatchError::Store(e.to_string()))?,
            )?,
            "projects" => serde_json::to_value(
                office_project::ProjectStore::new(backend.pool().clone(), ctx)
                    .list_projects(None)
                    .await
                    .map_err(|e| OfficeDispatchError::Store(e.to_string()))?,
            )?,
            "documents" => serde_json::to_value(
                office_docs::DocumentStore::new(backend.pool().clone(), ctx)
                    .list_all_documents(LIMIT)
                    .await
                    .map_err(|e| OfficeDispatchError::Store(e.to_string()))?,
            )?,
            "calendar" => serde_json::to_value(
                office_calendar::CalendarStore::new(backend.pool().clone(), ctx)
                    .list_meetings(None, LIMIT)
                    .await
                    .map_err(|e| OfficeDispatchError::Store(e.to_string()))?,
            )?,
            "finance" => serde_json::to_value(
                office_finance::FinanceStore::new(backend.pool().clone(), ctx)
                    .list_vouchers(LIMIT)
                    .await
                    .map_err(|e| OfficeDispatchError::Store(e.to_string()))?,
            )?,
            _ => {
                return Err(OfficeDispatchError::UnknownCapability(format!(
                    "office.export.{domain}"
                )))
            }
        };
        let count = records.as_array().map(Vec::len).unwrap_or(0);
        Ok(serde_json::json!({
            "domain": domain,
            "count": count,
            "records": records,
        }))
    }

    if cap_id == "office.export.all" {
        // 聚合全域导出：各域独立，单域失败不中止其余。
        let domains = [
            "invoices", "contracts", "employees", "attendance", "approvals", "tickets", "assets",
            "projects", "documents", "calendar", "finance",
        ];
        let mut out = serde_json::Map::new();
        let mut total: usize = 0;
        for d in domains {
            match export_one(d, ctx, backend).await {
                Ok(v) => {
                    if let Some(c) = v.get("count").and_then(|x| x.as_u64()) {
                        total += c as usize;
                    }
                    out.insert(d.to_string(), v);
                }
                Err(e) => {
                    out.insert(
                        d.to_string(),
                        serde_json::json!({
                            "domain": d,
                            "count": 0,
                            "records": [],
                            "error": e.to_string(),
                        }),
                    );
                }
            }
        }
        Ok(serde_json::json!({
            "domains": out,
            "total_count": total,
        }))
    } else {
        let domain = cap_id
            .strip_prefix("office.export.")
            .unwrap_or(cap_id);
        export_one(domain, ctx, backend).await
    }
}

/// A-19 内容自动各归各位能力分发。
async fn dispatch_content(
    cap_id: &str,
    args: serde_json::Value,
    router: &ContentRouter,
) -> Result<serde_json::Value, OfficeDispatchError> {
    use office_suite_core::content_router::{ClassifyInput, ContentRouteError};

    if cap_id == content_ids::CLASSIFY {
        let input: ClassifyInput = serde_json::from_value(args)
            .map_err(|e| OfficeDispatchError::Validation(format!("classify 入参解析失败: {e}")))?;
        let classification = router.route(&input);
        Ok(serde_json::json!({
            "kind": classification.kind.as_str(),
            "route": classification.route.as_str(),
            "basis": classification.basis,
        }))
    } else if cap_id == content_ids::AUTO_FILE {
        let input: ClassifyInput = serde_json::from_value(args)
            .map_err(|e| OfficeDispatchError::Validation(format!("auto_file 入参解析失败: {e}")))?;
        match router.dispatch(input).await {
            Ok(receipt) => Ok(serde_json::json!({
                "route": receipt.route.as_str(),
                "stored_id": receipt.stored_id,
                "note": receipt.note,
            })),
            Err(ContentRouteError::NoSinkForRoute(route)) => Err(OfficeDispatchError::Engine(
                format!("去向 `{route}` 未注册 sink")
            )),
            Err(ContentRouteError::DuplicateSink(route)) => Err(OfficeDispatchError::Engine(
                format!("去向 `{route}` 重复注册 sink")
            )),
            Err(ContentRouteError::IngestFailed { route, reason }) => Err(OfficeDispatchError::Engine(
                format!("`{route}` 落库失败: {reason}")
            )),
        }
    } else {
        Err(OfficeDispatchError::UnknownCapability(cap_id.to_string()))
    }
}

/// OfficeDispatchError → HTTP 状态码 + JSON body。
fn map_dispatch_error(e: OfficeDispatchError, cap_id: &str) -> impl IntoResponse {
    match e {
        OfficeDispatchError::UnknownCapability(msg) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "status": "unknown_capability",
                "reason": msg,
                "capability_id": cap_id,
            })),
        )
            .into_response(),
        OfficeDispatchError::Args(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "status": "bad_args",
                "reason": e.to_string(),
                "capability_id": cap_id,
            })),
        )
            .into_response(),
        OfficeDispatchError::Validation(msg) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({
                "status": "validation_error",
                "reason": msg,
                "capability_id": cap_id,
            })),
        )
            .into_response(),
        OfficeDispatchError::RequiresHumanApproval(ctx) => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({
                "status": "requires_human_approval",
                "context": ctx,
                "capability_id": cap_id,
            })),
        )
            .into_response(),
        OfficeDispatchError::Engine(msg) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({
                "status": "engine_error",
                "reason": msg,
                "capability_id": cap_id,
            })),
        )
            .into_response(),
        OfficeDispatchError::Store(msg) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "status": "store_error",
                "reason": msg,
                "capability_id": cap_id,
            })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use office_suite_core::{InstanceContext, LicenseSnapshot, OfficeCapabilityCategory};
    use std::sync::Mutex;
    use tower::ServiceExt;

    /// 串行化改 AGENTX_HOME 的单测，避免并行互踩。
    static SESSION_ENV_LOCK: Mutex<()> = Mutex::new(());

    fn test_state(gating: Arc<dyn GatingClient>) -> AppState {
        // GAP-1（2026-08-04）：默认 gating_decision = Unactivated（与 unactivated gating client 对齐）。
        // 需要 Active 的测试用 test_state_with_gating_decision。
        test_state_with_gating_decision(gating, OfficeGatingDecision {
            state: OfficeGatingState::Unactivated,
            source: "test",
        })
    }

    fn test_state_with_gating_decision(
        gating: Arc<dyn GatingClient>,
        decision: OfficeGatingDecision,
    ) -> AppState {
        let ctx = InstanceContext::new("test-org", "test-instance").unwrap();
        AppState {
            registry: Arc::new(build_capability_registry().unwrap()),
            gating,
            backend: None, // 单测无 DB
            instance_ctx: Arc::new(ctx),
            content_router: Arc::new(ContentRouter::new()),
            gating_decision: Arc::new(decision),
        }
    }

    fn active_snapshot() -> LicenseSnapshot {
        use chrono::Utc;
        LicenseSnapshot {
            license_id: "lic-test".into(),
            organization_id: "agentos-x-instance".into(),
            plan_id: "plan-test".into(),
            deployment_fingerprint_hash: "fp".into(),
            issued_at: Some(Utc::now()),
            expires_at: Some(Utc::now() + chrono::Duration::days(30)),
            grace_until: None,
        }
    }

    const TEST_TRUST: &str = "test-office-local-trust-token";

    /// 为 dispatch 单测准备 Main 会话 + 本机 trust token。调用方须持有 SESSION_ENV_LOCK。
    fn install_main_unlocked_session() {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("office-api-sess-{n}"));
        let _ = std::fs::create_dir_all(home.join("office"));
        let _ = std::fs::write(
            home.join("human_session.json"),
            r#"{"role":"main","office_unlocked":true,"account_id":"acct-test","updated_at":"2026-07-12T00:00:00Z"}"#,
        );
        let _ = std::fs::write(home.join("office/unlocked.flag"), b"1");
        std::env::set_var("AGENTX_HOME", &home);
        std::env::set_var("OFFICE_LOCAL_TRUST_TOKEN", TEST_TRUST);
        std::env::remove_var("OFFICE_L0_FULL_UNLOCK");
    }

    fn dispatch_req(uri: &str, body: &str) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json")
            .header("x-office-caller", "local_agent")
            .header("x-office-trust-token", TEST_TRUST)
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    /// 能力总目录 = 各业务 crate 注册数之和（与 build_capability_registry 单一事实源对齐）。
    #[test]
    fn capability_registry_is_sum_of_per_crate_registrations() {
        let total = build_capability_registry().unwrap().len();

        let mut f = OfficeCapabilityRegistry::new();
        office_fapiao::register_fapiao_capabilities(&mut f).unwrap();
        let mut fin = OfficeCapabilityRegistry::new();
        office_finance::register_finance_capabilities(&mut fin).unwrap();
        let mut a = OfficeCapabilityRegistry::new();
        office_approval::register_approval_capabilities(&mut a).unwrap();
        let mut h = OfficeCapabilityRegistry::new();
        office_hr::register_hr_capabilities(&mut h).unwrap();
        let mut rec = OfficeCapabilityRegistry::new();
        office_recruiting::register_recruiting_capabilities(&mut rec).unwrap();
        let mut cs = OfficeCapabilityRegistry::new();
        office_customerservice::register_customerservice_capabilities(&mut cs).unwrap();
        let mut asset = OfficeCapabilityRegistry::new();
        office_asset::register_asset_capabilities(&mut asset).unwrap();
        let mut gov = OfficeCapabilityRegistry::new();
        office_governance::register_governance_capabilities(&mut gov).unwrap();
        let mut org = OfficeCapabilityRegistry::new();
        office_org::register_org_capabilities(&mut org).unwrap();
        let mut p = OfficeCapabilityRegistry::new();
        office_project::register_project_capabilities(&mut p).unwrap();
        let mut fo = OfficeCapabilityRegistry::new();
        office_form::register_form_capabilities(&mut fo).unwrap();
        let mut b = OfficeCapabilityRegistry::new();
        office_bi::register_bi_capabilities(&mut b).unwrap();
        let mut m = OfficeCapabilityRegistry::new();
        office_mail::register_mail_capabilities(&mut m).unwrap();
        let mut l = OfficeCapabilityRegistry::new();
        office_ledger::register_contract_capabilities(&mut l).unwrap();
        let mut cal = OfficeCapabilityRegistry::new();
        office_calendar::register_calendar_capabilities(&mut cal).unwrap();
        let mut docs = OfficeCapabilityRegistry::new();
        office_docs::register_docs_capabilities(&mut docs).unwrap();
        let mut router = OfficeCapabilityRegistry::new();
        office_suite_core::content_router::register_content_router_capabilities(&mut router).unwrap();

        // P1（2026-08-04）：数据导出能力域（免费能力面·build_capability_registry 末尾注册）
        let mut export_reg = OfficeCapabilityRegistry::new();
        register_export_capabilities(&mut export_reg).unwrap();

        let sum = f.len()
            + fin.len()
            + a.len()
            + h.len()
            + rec.len()
            + cs.len()
            + asset.len()
            + gov.len()
            + org.len()
            + p.len()
            + fo.len()
            + b.len()
            + m.len()
            + l.len()
            + cal.len()
            + docs.len()
            + router.len()
            + export_reg.len();
        assert_eq!(total, sum, "能力总目录数应等于各 crate 注册数之和（含导出能力域）");
        assert!(total > 0, "能力总目录不应为空");
        // P1：导出能力域非空且全部 free_tier=true
        assert!(!export_reg.is_empty(), "导出能力域应非空");
        for c in export_reg.list() {
            assert!(c.free_tier, "导出能力 {} 必须 free_tier=true", c.id);
        }
    }

    #[test]
    fn capability_registry_covers_multiple_categories() {
        let reg = build_capability_registry().unwrap();
        for cat in [
            OfficeCapabilityCategory::Fapiao,
            OfficeCapabilityCategory::Finance,
            OfficeCapabilityCategory::Approval,
            OfficeCapabilityCategory::Hr,
            OfficeCapabilityCategory::Project,
            OfficeCapabilityCategory::Form,
            OfficeCapabilityCategory::Bi,
            OfficeCapabilityCategory::Mail,
        ] {
            assert!(
                !reg.by_category(cat).is_empty(),
                "分类 {} 应至少有一条能力",
                cat.as_str()
            );
        }
    }

    #[tokio::test]
    async fn health_endpoint_returns_ok_with_counts() {
        let app = office_router(test_state(Arc::new(PlaceholderGatingClient::unactivated())));
        let resp = app
            .oneshot(Request::builder().uri("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn capabilities_endpoint_lists_all() {
        let app = office_router(test_state(Arc::new(PlaceholderGatingClient::unactivated())));
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/office/capabilities")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    /// 本机信任 + Main → L0 免费放行；backend=None → 503。
    #[tokio::test]
    async fn dispatch_allowed_when_session_unlocked() {
        let _guard = SESSION_ENV_LOCK.lock().unwrap();
        install_main_unlocked_session();
        let app = office_router(test_state(Arc::new(PlaceholderGatingClient::unactivated())));
        let resp = app
            .oneshot(dispatch_req(
                "/api/v1/office/dispatch/office.approval.submit",
                "{}",
            ))
            .await
            .unwrap();
        assert_ne!(resp.status(), StatusCode::PAYMENT_REQUIRED);
        assert_ne!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    /// 无 trust 头 = 旁路 → 403 forbidden_sidepath（即使有 Main session）。
    #[tokio::test]
    async fn dispatch_sidepath_denied_without_trust() {
        let _guard = SESSION_ENV_LOCK.lock().unwrap();
        install_main_unlocked_session();
        let app = office_router(test_state(Arc::new(PlaceholderGatingClient::unactivated())));
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/office/dispatch/office.approval.submit")
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["reason"], "forbidden_sidepath");
    }

    #[tokio::test]
    async fn dispatch_export_allowed_when_unactivated() {
        let _guard = SESSION_ENV_LOCK.lock().unwrap();
        install_main_unlocked_session();
        let app = office_router(test_state(Arc::new(PlaceholderGatingClient::unactivated())));
        let resp = app
            .oneshot(dispatch_req(
                "/api/v1/office/dispatch/office.export.invoices",
                "{}",
            ))
            .await
            .unwrap();
        assert_ne!(resp.status(), StatusCode::PAYMENT_REQUIRED);
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn dispatch_no_db_returns_503_when_licensed() {
        let _guard = SESSION_ENV_LOCK.lock().unwrap();
        install_main_unlocked_session();
        let app = office_router(test_state_with_gating_decision(
            Arc::new(PlaceholderGatingClient::with_snapshot(active_snapshot())),
            OfficeGatingDecision { state: OfficeGatingState::Active, source: "test" },
        ));
        let resp = app
            .oneshot(dispatch_req(
                "/api/v1/office/dispatch/office.approval.submit",
                "{}",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn dispatch_unknown_capability_404_when_licensed() {
        let _guard = SESSION_ENV_LOCK.lock().unwrap();
        install_main_unlocked_session();
        let app = office_router(test_state_with_gating_decision(
            Arc::new(PlaceholderGatingClient::with_snapshot(active_snapshot())),
            OfficeGatingDecision { state: OfficeGatingState::Active, source: "test" },
        ));
        let resp = app
            .oneshot(dispatch_req(
                "/api/v1/office/dispatch/office.nonexistent.capability",
                "{}",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    /// L1 HR without office_l1 → 402 l1_required
    #[tokio::test]
    async fn dispatch_l1_hr_denied_without_entitlement() {
        let _guard = SESSION_ENV_LOCK.lock().unwrap();
        install_main_unlocked_session();
        std::env::remove_var("OFFICE_L1");
        let app = office_router(test_state(Arc::new(PlaceholderGatingClient::unactivated())));
        let resp = app
            .oneshot(dispatch_req(
                "/api/v1/office/dispatch/office.hr.department.manage",
                r#"{"action":"list"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::PAYMENT_REQUIRED);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let reason = v["reason"].as_str().unwrap_or("");
        assert!(
            reason == "l1_required" || reason == "office_l1_required",
            "got {v}"
        );
    }

    /// L1 HR with office_l1 + seat package under cap → past gate (503 no_db without backend).
    #[tokio::test]
    async fn dispatch_l1_hr_allowed_under_seat_cap() {
        let _guard = SESSION_ENV_LOCK.lock().unwrap();
        install_main_unlocked_session();
        let home = std::env::var("AGENTX_HOME").unwrap();
        std::fs::write(
            std::path::Path::new(&home).join("human_session.json"),
            r#"{"role":"main","office_unlocked":true,"account_id":"acct-1","office_l1":["hr"],"org_seat_package_active":true,"org_seat_cap":10,"org_seat_occupancy":["acct-1"]}"#,
        )
        .unwrap();
        std::env::remove_var("OFFICE_L1");
        let app = office_router(test_state(Arc::new(PlaceholderGatingClient::unactivated())));
        let resp = app
            .oneshot(dispatch_req(
                "/api/v1/office/dispatch/office.hr.department.manage",
                r#"{"action":"list"}"#,
            ))
            .await
            .unwrap();
        assert_ne!(resp.status(), StatusCode::PAYMENT_REQUIRED, "L1 under cap must not 402");
        assert_ne!(resp.status(), StatusCode::FORBIDDEN, "trusted path must not sidepath-deny");
        // backend None → 503
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    /// 11 distinct seat principals → seat_exceeded on L1 dispatch.
    #[tokio::test]
    async fn dispatch_l1_seat_exceeded_at_eleventh() {
        let _guard = SESSION_ENV_LOCK.lock().unwrap();
        install_main_unlocked_session();
        let home = std::env::var("AGENTX_HOME").unwrap();
        let occ: Vec<String> = (1..=10).map(|i| format!("\"p{i}\"")).collect();
        let json = format!(
            r#"{{"role":"main","office_unlocked":true,"account_id":"p11","office_l1":["hr"],"org_seat_package_active":true,"org_seat_cap":10,"org_seat_occupancy":[{}]}}"#,
            occ.join(",")
        );
        std::fs::write(
            std::path::Path::new(&home).join("human_session.json"),
            json,
        )
        .unwrap();
        let app = office_router(test_state(Arc::new(PlaceholderGatingClient::unactivated())));
        let resp = app
            .oneshot(dispatch_req(
                "/api/v1/office/dispatch/office.hr.department.manage",
                r#"{"action":"list"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::PAYMENT_REQUIRED);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["reason"], "seat_exceeded", "got {v}");
    }

    /// MCP HR call authorized under seat cap → not l1_required/forbidden (no_db ok).
    #[tokio::test]
    async fn mcp_hr_call_allowed_under_seat_cap() {
        let _guard = SESSION_ENV_LOCK.lock().unwrap();
        install_main_unlocked_session();
        let home = std::env::var("AGENTX_HOME").unwrap();
        std::fs::write(
            std::path::Path::new(&home).join("human_session.json"),
            r#"{"role":"main","office_unlocked":true,"account_id":"mcp-a1","office_l1":["hr"],"org_seat_package_active":true,"org_seat_occupancy":["mcp-a1"]}"#,
        )
        .unwrap();
        let app = office_router(test_state(Arc::new(PlaceholderGatingClient::unactivated())));
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/office/mcp/hr/call")
                    .header("content-type", "application/json")
                    .header("x-office-trust-token", TEST_TRUST)
                    .body(Body::from(
                        r#"{"tool":"office_hr_health","principal_id":"mcp-a1"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["ok"], true, "got {v}");
        assert_eq!(v["service"], "office-hr-mcp");
    }

    /// MCP HR call 11th principal → seat_exceeded
    #[tokio::test]
    async fn mcp_hr_call_seat_exceeded() {
        let _guard = SESSION_ENV_LOCK.lock().unwrap();
        install_main_unlocked_session();
        let home = std::env::var("AGENTX_HOME").unwrap();
        let occ: Vec<String> = (1..=10).map(|i| format!("\"p{i}\"")).collect();
        let json = format!(
            r#"{{"role":"main","office_l1":["hr"],"org_seat_package_active":true,"org_seat_occupancy":[{}]}}"#,
            occ.join(",")
        );
        std::fs::write(std::path::Path::new(&home).join("human_session.json"), json).unwrap();
        let app = office_router(test_state(Arc::new(PlaceholderGatingClient::unactivated())));
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/office/mcp/hr/call")
                    .header("content-type", "application/json")
                    .header("x-office-trust-token", TEST_TRUST)
                    .body(Body::from(
                        r#"{"tool":"office_hr_health","principal_id":"p11"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::PAYMENT_REQUIRED);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["error"], "seat_exceeded", "got {v}");
    }

    /// 访客/无会话 → session_denied（403）。
    #[tokio::test]
    async fn dispatch_denied_when_guest_session() {
        let _guard = SESSION_ENV_LOCK.lock().unwrap();
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("office-api-guest-{n}"));
        let _ = std::fs::create_dir_all(&home);
        let _ = std::fs::write(
            home.join("human_session.json"),
            r#"{"role":"guest","office_unlocked":false,"updated_at":"2026-07-12T00:00:00Z"}"#,
        );
        std::env::set_var("AGENTX_HOME", &home);
        let app = office_router(test_state_with_gating_decision(
            Arc::new(PlaceholderGatingClient::with_snapshot(active_snapshot())),
            OfficeGatingDecision { state: OfficeGatingState::Active, source: "test" },
        ));
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/office/dispatch/office.approval.submit")
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["status"], "session_denied");
    }

    /// L0 免费：Main + office_unlocked=false + trust → 仍放行 L0（到 503 no_db）。
    #[tokio::test]
    async fn dispatch_l0_free_when_office_unlocked_false() {
        let _guard = SESSION_ENV_LOCK.lock().unwrap();
        std::env::remove_var("OFFICE_L0_FULL_UNLOCK");
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("office-api-main-locked-{n}"));
        let _ = std::fs::create_dir_all(&home);
        let _ = std::fs::write(
            home.join("human_session.json"),
            r#"{"role":"main","office_unlocked":false,"principal_id":"human:locked","updated_at":"2026-07-12T00:00:00Z"}"#,
        );
        std::env::set_var("AGENTX_HOME", &home);
        std::env::set_var("OFFICE_LOCAL_TRUST_TOKEN", TEST_TRUST);
        let _ = std::fs::remove_file(home.join("office/unlocked.flag"));

        let app = office_router(test_state(Arc::new(PlaceholderGatingClient::unactivated())));
        let resp = app
            .oneshot(dispatch_req(
                "/api/v1/office/dispatch/office.approval.submit",
                "{}",
            ))
            .await
            .unwrap();
        assert_ne!(
            resp.status(),
            StatusCode::PAYMENT_REQUIRED,
            "L0 免费：office_unlocked=false 不应 402"
        );
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
}
