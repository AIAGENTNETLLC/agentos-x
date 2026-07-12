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
use axum::http::StatusCode;
use axum::{response::IntoResponse, routing::get, routing::post, Json, Router};
use chrono::Utc;
use office_suite_core::{
    content_router::{ContentRouter, capability_ids as content_ids},
    EosThinLayerGatingClient, GatingClient, GatingPgStore, InstanceContext,
    OfficeCapabilityRegistry, OfficeDispatchError, OfficePgBackend, PlaceholderGatingClient,
    OFFICE_SCHEMA,
};

mod content_sinks;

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
];

/// 进程级共享状态：能力总目录 + gating 客户端（许可证门）+ PG 后端 + 实例上下文（dispatch 用）。
#[derive(Clone)]
struct AppState {
    registry: Arc<OfficeCapabilityRegistry>,
    gating: Arc<dyn GatingClient>,
    /// 内置 PG 后端（dispatch 时构造各 store 用）。有 DB 时 Some，无 DB 时 None（dispatch 返错）。
    backend: Option<Arc<OfficePgBackend>>,
    /// 实例上下文（单租户·由 AX_ORG_ID + OFFICE_INSTANCE_ID 构造）。
    instance_ctx: Arc<InstanceContext>,
    /// A-19 内容自动各归各位路由器（含已注册的各去向 sink）。
    content_router: Arc<ContentRouter>,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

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

    let (maybe_pool, maybe_backend) = if let Ok(url) = std::env::var("AX_DATABASE_URL") {
        // ── 兜底路径（开发/测试） ──────────────────────────────────────────────────
        tracing::info!(
            "[office-suite-api] AX_DATABASE_URL 已设·跳过加密 PG·直接连 external PG"
        );
        _mounted_vault = None;
        _embedded_pg_handle = None;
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
            Ok((backend, pool, vault, pg_handle)) => {
                _mounted_vault = Some(vault);
                _embedded_pg_handle = Some(pg_handle);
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

/// 加密 PG 完整启动序列（生产路径·fail-closed）。
///
/// 返回 `(OfficePgBackend, PgPool, MountedVault, EmbeddedPgHandle)`。
/// 任一步失败返回 Err(reason string)，调用方设 backend=None·503。
async fn encrypted_pg_startup() -> Result<
    (
        OfficePgBackend,
        sqlx::PgPool,
        office_suite_core::MountedVault,
        Arc<office_suite_core::EmbeddedPgHandle>,
    ),
    String,
> {
    // ── 步骤 1：读 license.dat ──────────────────────────────────────────────────
    let license_dat = Path::new("/etc/agentx/office/license.dat");
    if !license_dat.exists() {
        return Err("license.dat 不存在·office 锁住".to_string());
    }
    let license_str = std::fs::read_to_string(license_dat)
        .map_err(|e| format!("读 license.dat 失败: {e}"))?;
    let license_str = license_str.trim().to_string();

    // ── 步骤 2：验签 ─────────────────────────────────────────────────────────────
    let pubkeys_path = Path::new("/etc/agentx/office/license_pubkeys.json");
    let pubkeys = office_suite_core::OfficePublicKeySet::load_from_json(pubkeys_path)
        .map_err(|e| format!("pubkeys 加载失败: {e}"))?;
    let anchor = office_suite_core::compute_machine_anchor()
        .map_err(|e| format!("compute_machine_anchor 失败: {e}"))?;
    let time_anchor = office_suite_core::MonotonicTimeAnchor::new(
        std::path::PathBuf::from("/etc/agentx/office/time.anchor"),
    );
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

    let license_id = &verified.license_id;
    tracing::info!("[office-suite-api] license 验签通过: license_id={license_id}");

    // ── 步骤 3：派生 data-key ────────────────────────────────────────────────────
    let machine_secret = std::env::var("EOS_AUTH_KEY")
        .map_err(|_| "EOS_AUTH_KEY 未设·fail-closed".to_string())?;
    let data_key = office_suite_core::derive_office_data_key(
        machine_secret.as_bytes(),
        license_id,
    );
    tracing::info!("[office-suite-api] data-key 派生完成");

    // ── 步骤 4：挂载 gocryptfs vault ────────────────────────────────────────────
    let vault = office_suite_core::EncryptedVault::new(
        "/var/lib/agentx/office-enc",
        "/run/agentx/office-mount",
    );
    let mounted = vault
        .init_and_mount(&data_key)
        .map_err(|e| format!("gocryptfs vault 挂载失败: {e}"))?;
    tracing::info!("[office-suite-api] gocryptfs vault 已挂载");

    // TODO: license 轮换检测（检测 license 变更 → vault.rotate_password）后续批次实现。
    // 当前 rotate_password 函数已在 EncryptedVault 实现，触发器留后续。

    // ── 步骤 5：spawn embedded postgres ──────────────────────────────────────────
    // 默认 = 镜像烤入的嵌入式 PG runtime（build-iso ROOTFS_PG_DIR=/opt/agentx/runtime/pg·与 daemon 记忆 PG 共用同一套 PG binary）。
    let pg_bin_dir_str = std::env::var("AGENTX_PG_BIN_DIR")
        .unwrap_or_else(|_| "/opt/agentx/runtime/pg/bin".to_string());
    let pg_bin_dir = std::path::PathBuf::from(&pg_bin_dir_str);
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

    // ── 步骤 6：连接 OfficePgBackend + ensure_schema ─────────────────────────────
    let pool = office_suite_core::connect_embedded_pool(&pg_socket_dir, "agentx_office")
        .await
        .map_err(|e| format!("connect embedded pool 失败: {e}"))?;

    // 复用 pool 直接构造 OfficePgBackend（避免二次连库）
    let backend = OfficePgBackend::from_pool(pool.clone());

    // ensure_schema（全 office 表·幂等）
    bootstrap_with_backend(&backend, &pool).await
        .map_err(|e| format!("bootstrap schema 失败: {e}"))?;

    Ok((backend, pool, mounted, pg_handle))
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
    Ok(registry)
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
        .route("/api/v1/office/dispatch/:capability_id", post(dispatch))
        .with_state(state)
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

/// 人会话门：须 Main 且 office_unlocked（产品真源 2026-07-12）。
/// 读 `$AGENTX_HOME/human_session.json`（默认 `/opt/agentx` 或 `$HOME/.agentx`）；
/// 不依赖 product-agentx 以避免 office 壳反向重依赖。
fn require_main_office_session() -> Result<(), String> {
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
    let unlocked = v
        .get("office_unlocked")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let flag = home.join("office/unlocked.flag").is_file();
    let license = std::path::Path::new("/etc/agentx/office/license.dat").is_file();
    if !(unlocked || flag || license) {
        return Err("office_locked_purchase_required".into());
    }
    Ok(())
}

/// 各域统一 dispatch 入口：会话门 → gating gate → approval_required → crate dispatch。
async fn dispatch(
    State(state): State<AppState>,
    AxumPath(capability_id): AxumPath<String>,
    body: axum::body::Bytes,
) -> impl IntoResponse {
    // ---- 0. 人会话门（主账号 + Office 开权）----
    if let Err(reason) = require_main_office_session() {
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

    // ---- 1. 许可证门 ----
    match state.gating.check_allowed().await {
        Err(e) => {
            return (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({
                    "status": "license_denied",
                    "reason": e.to_string(),
                    "capability_id": capability_id,
                })),
            )
                .into_response();
        }
        Ok(_license_state) => {}
    }

    // ---- 2. 能力存在性 ----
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
        office_approval::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.bi.") {
        office_bi::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.project.") {
        office_project::dispatch(cap_id, args, ctx, backend).await
    } else if cap_id.starts_with("office.form.") {
        office_form::dispatch(cap_id, args, ctx, backend).await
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
    } else {
        Err(OfficeDispatchError::UnknownCapability(cap_id.to_string()))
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
        let ctx = InstanceContext::new("test-org", "test-instance").unwrap();
        AppState {
            registry: Arc::new(build_capability_registry().unwrap()),
            gating,
            backend: None, // 单测无 DB
            instance_ctx: Arc::new(ctx),
            content_router: Arc::new(ContentRouter::new()),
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

    /// 为 dispatch 单测准备 Main+开权会话（写临时 AGENTX_HOME）。调用方须持有 SESSION_ENV_LOCK。
    fn install_main_unlocked_session() {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("office-api-sess-{n}"));
        let _ = std::fs::create_dir_all(home.join("office"));
        let _ = std::fs::write(
            home.join("human_session.json"),
            r#"{"role":"main","office_unlocked":true,"updated_at":"2026-07-12T00:00:00Z"}"#,
        );
        let _ = std::fs::write(home.join("office/unlocked.flag"), b"1");
        std::env::set_var("AGENTX_HOME", &home);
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
            + router.len();
        assert_eq!(total, sum, "能力总目录数应等于各 crate 注册数之和");
        assert!(total > 0, "能力总目录不应为空");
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

    /// gating 前置门：未激活 → dispatch 拒（403 license_denied）。
    #[tokio::test]
    async fn dispatch_denied_when_unactivated() {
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
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "未激活时业务调用应被许可证门拒绝");
    }

    /// gating 通过 + 已知能力 + 无 DB → 503 no_database。
    #[tokio::test]
    async fn dispatch_no_db_returns_503_when_licensed() {
        let _guard = SESSION_ENV_LOCK.lock().unwrap();
        install_main_unlocked_session();
        let app = office_router(test_state(Arc::new(PlaceholderGatingClient::with_snapshot(
            active_snapshot(),
        ))));
        let some_id = "office.approval.submit";
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/office/dispatch/{some_id}"))
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    /// gating 通过 + 未知能力 → 404。
    #[tokio::test]
    async fn dispatch_unknown_capability_404_when_licensed() {
        let _guard = SESSION_ENV_LOCK.lock().unwrap();
        install_main_unlocked_session();
        let app = office_router(test_state(Arc::new(PlaceholderGatingClient::with_snapshot(
            active_snapshot(),
        ))));
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/office/dispatch/office.nonexistent.capability")
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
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
        let app = office_router(test_state(Arc::new(PlaceholderGatingClient::with_snapshot(
            active_snapshot(),
        ))));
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

    /// Main + office_unlocked=false 且无 flag/license → session_denied（可见锁态业务拒）。
    #[tokio::test]
    async fn dispatch_denied_when_main_office_locked() {
        let _guard = SESSION_ENV_LOCK.lock().unwrap();
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("office-api-main-locked-{n}"));
        let _ = std::fs::create_dir_all(&home);
        // 无 office/unlocked.flag；不写 /etc license（测试机若有 license.dat 则跳过断言细节）
        let _ = std::fs::write(
            home.join("human_session.json"),
            r#"{"role":"main","office_unlocked":false,"principal_id":"human:locked","updated_at":"2026-07-12T00:00:00Z"}"#,
        );
        std::env::set_var("AGENTX_HOME", &home);
        // 确保 home 下无 unlocked flag
        let _ = std::fs::remove_file(home.join("office/unlocked.flag"));

        let app = office_router(test_state(Arc::new(PlaceholderGatingClient::with_snapshot(
            active_snapshot(),
        ))));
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
        // 若系统存在全局 license.dat 则可能放行到后续门；无 license 时必须 403 session_denied
        if !std::path::Path::new("/etc/agentx/office/license.dat").is_file() {
            assert_eq!(resp.status(), StatusCode::FORBIDDEN);
            let body = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(v["status"], "session_denied");
            let reason = v["reason"].as_str().unwrap_or("");
            assert!(
                reason.contains("office_locked") || reason.contains("purchase"),
                "reason={reason}"
            );
        } else {
            // 有全局 license 时会话门放行；仍须非 200（无 DB 等）— 至少不是无门禁
            assert_ne!(resp.status(), StatusCode::OK);
        }
    }
}
