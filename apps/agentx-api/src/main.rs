use axum::{
    extract::{ConnectInfo, Path, Query, State},
    http::StatusCode,
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse,
    },
    routing::{delete, get, post},
    Json, Router,
};
use futures::stream::Stream;
use product_agentx::api::{
    AgentXApiError, AgentXApiService, AgentXRuntimeHeartbeatRequest, BindAgentXAgentRequest,
    CreateAgentXAgentRequest, CreateAgentXRunRequest, RecordAgentXEvidenceRequest,
    RegisterAgentXRuntimeRequest, TestRunAgentXAgentRequest,
};
use product_agentx::human_session::{
    load_session, login_main_with_im, refresh_office_unlock, renew_session_access,
    set_office_unlocked, switch_to_guest, SessionPublicView, SessionRole,
};
use product_agentx::llm_profiles::{
    self, UpsertProfileRequest, complete_oauth_login, logout_oauth,
};
use product_agentx::runtime::{ApprovalDecision, RuntimeShell};
use serde::{Deserialize, Serialize};
use std::{convert::Infallible, env, net::SocketAddr, path::PathBuf, sync::Arc};
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt as _;

/// daemon→applet 主动推送通道容量（积压超此值的旧消息丢弃，applet 重连后拿最新）。
const PUSH_CHANNEL_CAPACITY: usize = 256;

// ─── 对话状态（applet ↔ agentx-api IPC）──────────────────────────────────────

/// 共享应用状态：AgentX API service（agent/runtime 注册） + RuntimeShell（LLM 对话）
/// + 主动推送广播通道（daemon → 所有连接的 applet）。
#[derive(Clone)]
struct AppState {
    api: AgentXApiService,
    shell: Arc<RuntimeShell>,
    /// daemon→applet 主动消息广播。`/notify` 发送，`/push`（SSE）订阅。
    push_tx: broadcast::Sender<String>,
    /// llm.json 落点（写 LLM 配置 + reload 用）。
    storage_path: PathBuf,
}

/// POST /api/v1/ax/chat 请求体
#[derive(Debug, Deserialize)]
struct ChatRequest {
    /// 用户输入文字
    message: String,
    /// 历史对话（true=用户，false=agent）最多 20 轮
    #[serde(default)]
    history: Vec<(bool, String)>,
}

/// POST /api/v1/ax/chat 响应体
#[derive(Debug, Serialize)]
struct ChatResponse {
    reply: String,
}

/// POST /api/v1/ax/llm-config 请求体（applet 设置表单）。
/// 写入 `<home>/llm.json`（0600 原子）后调 `shell.reload_llm()` 立即生效，无需重启。
#[derive(Debug, Deserialize)]
struct LlmConfigRequest {
    /// 协议：openai_chat / openai_responses / anthropic
    protocol: String,
    base_url: String,
    model: String,
    api_key: String,
}

/// GET /api/v1/ax/llm-config 响应体（绝不回显 api_key 本体，仅报已配与否）。
#[derive(Debug, Serialize)]
struct LlmConfigStatus {
    configured: bool,
    protocol: String,
    base_url: String,
    model: String,
    /// api_key 是否已设置（true/false），不回显内容。
    has_api_key: bool,
}

/// POST /api/v1/ax/notify 请求体（daemon 主动推一条消息到 applet popup）。
#[derive(Debug, Deserialize)]
struct NotifyRequest {
    text: String,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let home = env::var("AGENTX_HOME").unwrap_or_else(|_| {
        dirs::home_dir()
            .map(|h| h.join(".agentx").to_string_lossy().to_string())
            .unwrap_or_else(|| "/opt/agentx".to_string())
    });
    let storage_path = PathBuf::from(&home);
    let (push_tx, _) = broadcast::channel::<String>(PUSH_CHANNEL_CAPACITY);
    let state = AppState {
        api: AgentXApiService::new(),
        shell: Arc::new(RuntimeShell::new(storage_path.clone())),
        push_tx,
        storage_path,
    };

    let bind_addr = bind_addr_from_env();
    let listener = tokio::net::TcpListener::bind(bind_addr)
        .await
        .expect("bind agentx-api");
    // ConnectInfo required for notify push loopback check
    axum::serve(
        listener,
        agentx_router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .expect("serve agentx-api");
}

fn bind_addr_from_env() -> SocketAddr {
    env::var("AGENTX_API_BIND_ADDR")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(|| "127.0.0.1:18086".parse().expect("default bind addr"))
}

fn agentx_router(state: AppState) -> Router {
    Router::new()
        // HTML 壳路由 REMOVED（2026-08-06）：禁 web 套壳决策
        .route("/health", get(health))
        .route("/api/v1/ax/templates", get(list_templates))
        .route("/api/v1/ax/ota/updates", get(agentx_ota_updates))
        .route("/api/v1/ax/ota/status", get(agentx_ota_status))
        .route("/api/v1/ax/ota/check", get(agentx_ota_check))
        .route("/api/v1/ax/ota/apply", post(agentx_ota_apply))
        .route("/api/v1/ax/ota/base/status", get(agentx_ota_base_status))
        .route("/api/v1/ax/ota/base/check", get(agentx_ota_base_check))
        .route("/api/v1/ax/ota/base/apply", post(agentx_ota_base_apply))
        // 系统通知总线（云端→本机 · UI 只订阅）
        .route("/api/v1/ax/notify", get(agentx_notify_list))
        .route("/api/v1/ax/notify/unread-count", get(agentx_notify_unread))
        .route("/api/v1/ax/notify/poll", post(agentx_notify_poll))
        .route("/api/v1/ax/notify/push", post(agentx_notify_push))
        .route("/api/v1/ax/notify/wait", get(agentx_notify_wait))
        .route("/api/v1/ax/notify/:id", get(agentx_notify_get))
        .route("/api/v1/ax/notify/:id/ack", post(agentx_notify_ack))
        .route("/api/v1/ax/agents", post(create_agent))
        .route("/api/v1/ax/agents/:agent_id/bind", post(bind_agent))
        .route(
            "/api/v1/ax/agents/:agent_id/test-run",
            post(test_run_agent),
        )
        .route(
            "/api/v1/ax/runtimes",
            get(list_runtimes).post(register_runtime),
        )
        .route(
            "/api/v1/ax/runtimes/:runtime_id/heartbeat",
            post(record_heartbeat),
        )
        .route(
            "/api/v1/ax/runtimes/:runtime_id/evidence",
            get(runtime_evidence).post(record_runtime_evidence),
        )
        .route("/api/v1/ax/runs", post(create_run))
        .route("/api/v1/ax/runs/:run_id", get(get_run))
        // ── 对话端点：applet 通过此端点连 AgentX LLM 对话 ──
        .route("/api/v1/ax/chat", post(chat))
        // ── LLM 配置：applet 设置表单读/写 llm.json（写后即时 reload） ──
        .route("/api/v1/ax/llm-config", get(get_llm_config).post(set_llm_config))
        // ── LLM 多 profile（CC Switch 对标 · UI 契约 SPEC 2026-07-19）──
        .route("/api/v1/ax/llm/status", get(llm_status))
        .route("/api/v1/ax/llm/presets", get(llm_presets))
        .route("/api/v1/ax/llm/profiles", get(llm_profiles_list).post(llm_profiles_upsert))
        .route(
            "/api/v1/ax/llm/profiles/:id/enable",
            post(llm_profile_enable),
        )
        .route("/api/v1/ax/llm/profiles/:id", delete(llm_profile_delete))
        .route("/api/v1/ax/llm/test", post(llm_test))
        .route("/api/v1/ax/llm/oauth/login", post(llm_oauth_login))
        .route("/api/v1/ax/llm/oauth/poll", post(llm_oauth_poll))
        .route("/api/v1/ax/llm/oauth/logout", post(llm_oauth_logout))
        .route(
            "/api/v1/ax/llm/oauth/complete",
            post(llm_oauth_complete),
        )
        // ── 主动推送：daemon POST /notify 广播 → applet GET /push (SSE) 订阅 ──
        .route("/api/v1/ax/notify", post(notify))
        .route("/api/v1/ax/push", get(push_stream))
        // ── 产能数据：订阅权益 + 本月用量合并（WP-3a #15 数据层）──
        .route("/api/v1/ax/capacity", get(get_capacity))
        // ── T-PROJ-2 投影层：检查点推送 + 人类反馈端点 ──
        .route("/api/v1/ax/projection/pending", get(projection_pending))
        .route("/api/v1/ax/projection/:id", get(projection_get))
        .route("/api/v1/ax/projection/:id/feedback", post(projection_feedback))
        .route("/api/v1/ax/projection/notify", post(projection_notify))
        // ── Live View Phase A：场景图快照 + 视口心跳 + 轮询事件 ──
        .route("/api/v1/ax/live-view/active", get(live_view_active))
        .route("/api/v1/ax/live-view/heartbeat", post(live_view_heartbeat))
        .route("/api/v1/ax/live-view/events", get(live_view_events))
        .route("/api/v1/ax/live-view/interaction", post(live_view_interaction))
        // ── 人会话：主账号 IM account-login / 访客 / whoami（无头·SSH 可 curl）──
        .route("/api/v1/ax/auth/main-login", post(auth_main_login))
        .route("/api/v1/ax/auth/guest", post(auth_guest))
        .route("/api/v1/ax/auth/logout", post(auth_guest))
        .route("/api/v1/ax/auth/session", get(auth_session))
        .route("/api/v1/ax/auth/office-refresh", post(auth_office_refresh))
        .route("/api/v1/ax/auth/office-unlock", post(auth_office_unlock))
        .route("/api/v1/ax/auth/session-renew", post(auth_session_renew))
        .route("/api/v1/ax/auth/visibility", get(auth_visibility))
        // P1 主链：人登录 + agent 注册 + office 锁态 单一查询面
        .route("/api/v1/ax/auth/chain-status", get(auth_chain_status))
        // 驱动（系统能力：访客可用 list；download-install 无头）
        .route("/api/v1/ax/driver/lsmod", get(driver_lsmod))
        .route("/api/v1/ax/driver/available", get(driver_available))
        .route("/api/v1/ax/driver/download-install", post(driver_download_install))
        // /settings/* 重叠路由 REMOVED（2026-08-06）：与原生设置面板功能重叠，无调用方
        .route("/api/v1/ax/host/addresses", get(host_addresses))
        .with_state(state)
    }

// settings handlers REMOVED（2026-08-06）：与原生设置面板功能重叠，无调用方

async fn host_addresses() -> impl IntoResponse {
    match tokio::task::spawn_blocking(product_agentx::os_settings::host_addresses).await {
        Ok(v) => (
            StatusCode::OK,
            Json(serde_json::to_value(v).unwrap_or_default()),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": format!("join: {e}"),
                "message": format!("读取本机地址失败：{e}")
            })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct DriverDownloadInstallRequest {
    url: String,
    sha256: Option<String>,
    modprobe: Option<String>,
    #[serde(default = "default_driver_dest")]
    dest_dir: String,
}

fn default_driver_dest() -> String {
    "/var/lib/agentx/drivers".into()
}

async fn driver_lsmod() -> impl IntoResponse {
    match product_agentx::driver_manager::lsmod() {
        Ok(rows) => (StatusCode::OK, Json(serde_json::to_value(rows).unwrap_or_default())).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

async fn driver_available() -> impl IntoResponse {
    match product_agentx::driver_manager::available_modules() {
        Ok(rows) => (StatusCode::OK, Json(serde_json::to_value(rows).unwrap_or_default())).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

async fn driver_download_install(
    Json(body): Json<DriverDownloadInstallRequest>,
) -> impl IntoResponse {
    let dest = body.dest_dir.clone();
    let url = body.url.clone();
    let sha = body.sha256.clone();
    let mp = body.modprobe.clone();
    let result = tokio::task::spawn_blocking(move || {
        product_agentx::driver_manager::download_and_install_driver(
            &url,
            std::path::Path::new(&dest),
            sha.as_deref(),
            mp.as_deref(),
        )
    })
    .await;
    match result {
        Ok(Ok(r)) => (StatusCode::OK, Json(serde_json::to_value(r).unwrap_or_default())).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

/// POST /api/v1/ax/auth/main-login — body {email,password} → IM account-login → Main 会话
#[derive(Debug, Deserialize)]
struct MainLoginRequest {
    email: String,
    password: String,
}

async fn auth_main_login(
    State(state): State<AppState>,
    Json(body): Json<MainLoginRequest>,
) -> impl IntoResponse {
    // 在 blocking 池调 IM（密码不入 tracing）
    let home = state.storage_path.clone();
    let email = body.email;
    let password = body.password;
    let result = tokio::task::spawn_blocking(move || login_main_with_im(&home, &email, &password))
        .await;
    match result {
        Ok(Ok(session)) => {
            // P1：登录成功后回主链快照（人 + office 锁态 + agent 注册态）
            let chain = product_agentx::mainchain::main_chain_status(&state.storage_path).ok();
            // 2026-08-05 修复：登录成功后写触发文件，通知 agentX 重试身份认证 + 热加载 LLM + 重连 WSS。
            // 根因：agentX 启动时若网络未就绪，身份认证一次性失败降级 unsigned_local，永不重试；
            // 用户点登录按钮只写本地 session，不通知 agentX → IM 永远不可用。此处补触发文件机制。
            // 触发文件内容含时间戳，agentX tick 循环检查时间戳是否比上次处理的新，避免重复处理。
            let trigger_dir = std::path::Path::new("/opt/agentx/trigger");
            let _ = std::fs::create_dir_all(trigger_dir);
            let trigger_file = trigger_dir.join("retry_identity");
            let _ = std::fs::write(
                &trigger_file,
                serde_json::json!({
                    "triggered_at": std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis().to_string())
                        .unwrap_or_default(),
                    "reason": "main_login_success",
                    "principal_id": session.principal_id,
                })
                .to_string(),
            );
            eprintln!("[agentx-api] main-login success → wrote trigger/retry_identity (agentX will retry identity bootstrap + reload LLM + reconnect WSS)");
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "session": SessionPublicView::from(&session),
                    "chain": chain,
                })),
            )
                .into_response()
        }
        Ok(Err(e)) => (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "error": "main_login_failed",
                "message": e.to_string(),
            })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": "join_error",
                "message": e.to_string(),
            })),
        )
            .into_response(),
    }
}

async fn auth_guest(State(state): State<AppState>) -> impl IntoResponse {
    match switch_to_guest(&state.storage_path) {
        Ok(session) => {
            let view = SessionPublicView::from(&session);
            (StatusCode::OK, Json(serde_json::to_value(view).unwrap_or_default())).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

async fn auth_session(State(state): State<AppState>) -> impl IntoResponse {
    match load_session(&state.storage_path) {
        Ok(session) => {
            let view = SessionPublicView::from(&session);
            (StatusCode::OK, Json(serde_json::to_value(view).unwrap_or_default())).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

async fn auth_office_refresh(State(state): State<AppState>) -> impl IntoResponse {
    match refresh_office_unlock(&state.storage_path) {
        Ok(session) => {
            let view = SessionPublicView::from(&session);
            (StatusCode::OK, Json(serde_json::to_value(view).unwrap_or_default())).into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct OfficeUnlockRequest {
    /// true=开权 false=关权
    unlocked: bool,
}

async fn auth_office_unlock(
    State(state): State<AppState>,
    Json(body): Json<OfficeUnlockRequest>,
) -> impl IntoResponse {
    // GAP-6（2026-08-04）：office-unlock 端点加固——须 Main 会话才能调。
    // 防止访客或未登录态擅自写入 office_unlocked（虽绑 127.0.0.1，仍补鉴权门）。
    if let Err((code, msg)) = require_main_session(&state.storage_path) {
        return (
            code,
            Json(serde_json::json!({
                "error": msg,
                "hint": "office-unlock 仅主账号可调用（付费/绑定后由主路径写入）",
            })),
        )
            .into_response();
    }
    match set_office_unlocked(&state.storage_path, body.unlocked) {
        Ok(session) => {
            let view = SessionPublicView::from(&session);
            (StatusCode::OK, Json(serde_json::to_value(view).unwrap_or_default())).into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

async fn auth_session_renew(State(state): State<AppState>) -> impl IntoResponse {
    let home = state.storage_path.clone();
    let result = tokio::task::spawn_blocking(move || renew_session_access(&home)).await;
    match result {
        Ok(Ok(session)) => {
            let view = SessionPublicView::from(&session);
            (StatusCode::OK, Json(serde_json::to_value(view).unwrap_or_default())).into_response()
        }
        Ok(Err(e)) => (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

async fn auth_visibility(State(state): State<AppState>) -> impl IntoResponse {
    match load_session(&state.storage_path) {
        Ok(session) => {
            let v = session.visibility();
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "role": session.role,
                    "visibility": v,
                    "nav": {
                        "im": { "visible": v.im_visible, "usable": v.im_usable },
                        "office": {
                            "visible": v.office_visible,
                            "usable": v.office_usable,
                            "lock_reason": v.office_lock_reason,
                        },
                        "network": { "visible": true, "usable": true },
                        "system": { "visible": true, "usable": true },
                    }
                })),
            )
                .into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

/// GET /api/v1/ax/auth/chain-status — P1 人/agent/office 主链单一查询面
async fn auth_chain_status(State(state): State<AppState>) -> impl IntoResponse {
    match product_agentx::mainchain::main_chain_status(&state.storage_path) {
        Ok(st) => (
            StatusCode::OK,
            Json(serde_json::to_value(&st).unwrap_or_default()),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

/// 门禁：主账号才允许的 API（chat 对访客仍开放——属 OS 对话；Office 工具在 executor 侧硬拦）。
fn require_main_session(storage: &std::path::Path) -> Result<(), (StatusCode, String)> {
    match load_session(storage) {
        Ok(s) if s.role == SessionRole::Main => Ok(()),
        Ok(_) => Err((
            StatusCode::FORBIDDEN,
            "main_account_required".into(),
        )),
        Err(e) => Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
    }
}

async fn health() -> impl IntoResponse {
    Json(serde_json::json!({"status":"ok","service":"agentx-api","chat_endpoint":"/api/v1/ax/chat"}))
}

#[derive(Debug, Deserialize)]
struct OtaUpdateQuery {
    product: Option<String>,
    platform: Option<String>,
    current_version: Option<String>,
    current_build: Option<i64>,
    channel: Option<String>,
}

/// GET /api/v1/ax/ota/status — 发布源 + 本机版本 + 公钥是否就绪
async fn agentx_ota_status(State(state): State<AppState>) -> impl IntoResponse {
    let view = product_agentx::ota_product::ota_status(&state.storage_path);
    (StatusCode::OK, Json(serde_json::to_value(view).unwrap_or_default())).into_response()
}

/// GET /api/v1/ax/ota/check — 从发布源拉 latest.json，报告是否可升级
async fn agentx_ota_check(State(state): State<AppState>) -> impl IntoResponse {
    let home = state.storage_path.clone();
    let result = tokio::task::spawn_blocking(move || {
        product_agentx::ota_product::check_for_update(&home)
    })
    .await;
    match result {
        Ok(Ok(v)) => (StatusCode::OK, Json(serde_json::to_value(v).unwrap_or_default())).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "error": e.to_string(), "ok": false })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct OtaApplyBody {
    #[serde(default)]
    force_downgrade: bool,
    /// 必须 true 才执行（防误触）
    #[serde(default)]
    confirm: bool,
}

/// POST /api/v1/ax/ota/apply — 下载签名制品 → 验签 → 落盘（已装盘用户唯一升级路径）
async fn agentx_ota_apply(
    State(state): State<AppState>,
    Json(body): Json<OtaApplyBody>,
) -> impl IntoResponse {
    if !body.confirm {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "ok": false,
                "error": "confirm_required",
                "message": "POST body 必须含 confirm:true 才会执行 OTA"
            })),
        )
            .into_response();
    }
    let home = state.storage_path.clone();
    let force = body.force_downgrade;
    let result = tokio::task::spawn_blocking(move || {
        product_agentx::ota_product::apply_update(&home, force)
    })
    .await;
    match result {
        Ok(Ok(v)) => (StatusCode::OK, Json(serde_json::to_value(v).unwrap_or_default())).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": e.to_string(), "message": e.to_string() })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// GET /api/v1/ax/ota/base/status — 底座安全包频道（agentos-base）
async fn agentx_ota_base_status(State(state): State<AppState>) -> impl IntoResponse {
    let view = product_agentx::ota_product::ota_base_status(&state.storage_path);
    (StatusCode::OK, Json(serde_json::to_value(view).unwrap_or_default())).into_response()
}

/// GET /api/v1/ax/ota/base/check — 检查 agentos-base 是否有新版本
async fn agentx_ota_base_check(State(state): State<AppState>) -> impl IntoResponse {
    let home = state.storage_path.clone();
    let result = tokio::task::spawn_blocking(move || {
        product_agentx::ota_product::check_for_base_update(&home)
    })
    .await;
    match result {
        Ok(Ok(v)) => (StatusCode::OK, Json(serde_json::to_value(v).unwrap_or_default())).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "error": e.to_string(), "ok": false })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// POST /api/v1/ax/ota/base/apply — 应用底座安全包（内核/tar/ntfs · 可能需重启）
async fn agentx_ota_base_apply(
    State(state): State<AppState>,
    Json(body): Json<OtaApplyBody>,
) -> impl IntoResponse {
    if !body.confirm {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "ok": false,
                "error": "confirm_required",
                "message": "POST body 必须含 confirm:true 才会执行 base-security OTA"
            })),
        )
            .into_response();
    }
    let home = state.storage_path.clone();
    let force = body.force_downgrade;
    let result = tokio::task::spawn_blocking(move || {
        product_agentx::ota_product::apply_base_update(&home, force)
    })
    .await;
    match result {
        Ok(Ok(v)) => (StatusCode::OK, Json(serde_json::to_value(v).unwrap_or_default())).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": e.to_string(), "message": e.to_string() })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

// ── 系统通知总线（Windows/macOS Action Center 同级 · 系统层）──────────────

#[derive(Debug, Deserialize)]
struct NotifyListQuery {
    #[serde(default)]
    unread_only: bool,
    #[serde(default)]
    include_dismissed: bool,
    category: Option<String>,
    limit: Option<usize>,
}

fn parse_notify_category(s: &str) -> Option<product_agentx::ota_notify::NotifyCategory> {
    use product_agentx::ota_notify::NotifyCategory;
    match s {
        "system_update" => Some(NotifyCategory::SystemUpdate),
        "security" => Some(NotifyCategory::Security),
        "agent" => Some(NotifyCategory::Agent),
        "system" => Some(NotifyCategory::System),
        "info" => Some(NotifyCategory::Info),
        _ => None,
    }
}

/// GET /api/v1/ax/notify — 列出本机系统通知中心
async fn agentx_notify_list(
    State(state): State<AppState>,
    Query(q): Query<NotifyListQuery>,
) -> impl IntoResponse {
    let home = state.storage_path.clone();
    let filter = product_agentx::ota_notify::ListFilter {
        unread_only: q.unread_only,
        include_dismissed: q.include_dismissed,
        category: q.category.as_deref().and_then(parse_notify_category),
        limit: q.limit,
    };
    match product_agentx::ota_notify::list_notifications(&home, &filter) {
        Ok(items) => {
            let summary = product_agentx::ota_notify::unread_summary(&home).ok();
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "schema_version": "agentnet.system_notify.v1",
                    "items": items,
                    "unread_count": summary.as_ref().map(|s| s.unread_count).unwrap_or(0),
                    "has_system_update": summary.as_ref().map(|s| s.has_system_update).unwrap_or(false),
                    "ui": {
                        "toast": "show primary action for severity>=important",
                        "center": "GET /api/v1/ax/notify",
                        "ack": "POST /api/v1/ax/notify/{id}/ack",
                        "apply_runtime": "POST /api/v1/ax/ota/apply {\"confirm\":true}",
                        "apply_base": "POST /api/v1/ax/ota/base/apply {\"confirm\":true}"
                    }
                })),
            )
                .into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// GET /api/v1/ax/notify/unread-count — 角标
async fn agentx_notify_unread(State(state): State<AppState>) -> impl IntoResponse {
    match product_agentx::ota_notify::unread_summary(&state.storage_path) {
        Ok(s) => (StatusCode::OK, Json(serde_json::to_value(s).unwrap_or_default())).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// POST /api/v1/ax/notify/poll — 立即探测 CDN 并入队（timer / UI「检查更新」可调）
async fn agentx_notify_poll(State(state): State<AppState>) -> impl IntoResponse {
    let home = state.storage_path.clone();
    let result = tokio::task::spawn_blocking(move || {
        product_agentx::ota_notify::poll_cloud_and_enqueue(&home)
    })
    .await;
    match result {
        Ok(Ok(v)) => (StatusCode::OK, Json(serde_json::to_value(v).unwrap_or_default())).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct NotifyPushBody {
    #[serde(flatten)]
    notification: product_agentx::ota_notify::SystemNotification,
    /// 有 signature = 云端签名 push（Ed25519 · OTA 公钥）；无 = 仅信任 loopback
    #[serde(default)]
    signature: Option<String>,
}

/// POST /api/v1/ax/notify/push
/// - 带 signature：云端签名投递（真云→机）
/// - 无 signature：仅 127.0.0.1 / ::1 可注入（本机 agent）
async fn agentx_notify_push(
    State(state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(body): Json<NotifyPushBody>,
) -> impl IntoResponse {
    let home = state.storage_path.clone();
    let mut n = body.notification;
    if n.source.is_empty() {
        n.source = "push".into();
    }
    let result = if let Some(sig) = body.signature.filter(|s| !s.trim().is_empty()) {
        product_agentx::ota_notify::ingest_signed_push(
            &home,
            product_agentx::ota_notify::SignedPushRequest {
                notification: n,
                signature: sig,
            },
        )
    } else {
        let loopback = addr.ip().is_loopback();
        if !loopback {
            return (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({
                    "ok": false,
                    "error": "unsigned_push_loopback_only",
                    "message": "非 loopback 推送必须带 Ed25519 signature（OTA 公钥）"
                })),
            )
                .into_response();
        }
        product_agentx::ota_notify::ingest_push(&home, n)
    };
    match result {
        Ok(item) => (
            StatusCode::CREATED,
            Json(serde_json::json!({ "ok": true, "item": item, "path": "push" })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct NotifyWaitQuery {
    /// ISO8601 or unix ms — wait until inbox.updated_at > since
    since: Option<String>,
    /// max seconds (cap 60)
    #[serde(default = "default_wait_timeout")]
    timeout_sec: u64,
}

fn default_wait_timeout() -> u64 {
    25
}

/// GET /api/v1/ax/notify/wait — long-poll（UI 近推送；不替代系统 poll）
async fn agentx_notify_wait(
    State(state): State<AppState>,
    Query(q): Query<NotifyWaitQuery>,
) -> impl IntoResponse {
    let home = state.storage_path.clone();
    let since_ms: Option<i64> = q.since.as_deref().and_then(|s| s.parse::<i64>().ok());
    let timeout = std::time::Duration::from_secs(q.timeout_sec.min(60).max(1));
    let result = tokio::task::spawn_blocking(move || {
        product_agentx::ota_notify::wait_for_inbox_change_ms(&home, since_ms, timeout)
    })
    .await;
    match result {
        Ok(Ok(s)) => (StatusCode::OK, Json(serde_json::to_value(s).unwrap_or_default())).into_response(),
        Ok(Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// GET /api/v1/ax/notify/:id
async fn agentx_notify_get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match product_agentx::ota_notify::get_notification(&state.storage_path, &id) {
        Ok(item) => (StatusCode::OK, Json(serde_json::to_value(item).unwrap_or_default())).into_response(),
        Err(product_agentx::ota_notify::NotifyError::NotFound(_)) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "not_found", "id": id })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct NotifyAckBody {
    /// read | dismiss | later | acted
    action: String,
}

/// POST /api/v1/ax/notify/:id/ack
async fn agentx_notify_ack(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<NotifyAckBody>,
) -> impl IntoResponse {
    match product_agentx::ota_notify::ack_notification(&state.storage_path, &id, &body.action) {
        Ok(item) => (StatusCode::OK, Json(serde_json::json!({ "ok": true, "item": item }))).into_response(),
        Err(product_agentx::ota_notify::NotifyError::NotFound(_)) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "not_found", "id": id })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// GET /api/v1/ax/ota/updates — 兼容旧客户端；优先发布源，失败再回落 env 投影
async fn agentx_ota_updates(
    State(state): State<AppState>,
    Query(query): Query<OtaUpdateQuery>,
) -> impl IntoResponse {
    let home = state.storage_path.clone();
    let channel = query
        .channel
        .clone()
        .unwrap_or_else(|| "stable".to_string());
    if let Ok(Ok(check)) = tokio::task::spawn_blocking(move || {
        product_agentx::ota_product::check_for_update(&home)
    })
    .await
    {
        let latest = check.latest.as_ref();
        return Json(serde_json::json!({
            "schema_version": "agentnet.ota_update.v2",
            "product": latest.map(|l| l.product.clone()).unwrap_or_else(|| "agentx-runtime".into()),
            "channel": channel,
            "platform": query.platform.unwrap_or_else(|| "desktop".to_string()),
            "current": {
                "version": check.current_version,
            },
            "latest": latest.map(|l| serde_json::json!({
                "version": l.version,
                "build_number": l.build,
                "download_url": l.download_url,
                "checksum_sha256": l.artifact_sha256,
                "signature_present": !l.signature.is_empty(),
                "notes": l.notes,
            })),
            "update_available": check.update_available,
            "blocked": check.blocked,
            "blocked_reason": check.blocked_reason,
            "latest_index_url": check.latest_index_url,
            "message": check.message,
            "path": "signed_release_index",
            "ui": { "check": "GET /api/v1/ax/ota/check", "apply": "POST /api/v1/ax/ota/apply" },
            "safety": {
                "prechecks": ["ed25519_signature", "artifact_sha256", "anti_downgrade"],
                "policy": "installed_instances_upgrade_via_ota_only"
            }
        }))
        .into_response();
    }

    // fallback: env-only projection (legacy bake / lab)
    let product = query
        .product
        .unwrap_or_else(|| "agentx-runtime".to_string());
    let prefix = "AGENTX";
    let latest_version = env::var(format!("{prefix}_LATEST_VERSION"))
        .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string());
    Json(serde_json::json!({
        "schema_version": "agentnet.ota_update.v1_env_fallback",
        "product": product,
        "channel": channel,
        "latest": { "version": latest_version },
        "update_available": false,
        "blocked": true,
        "blocked_reason": "release_index_unreachable_use_env_or_publish_latest_json",
        "message": "发布源不可达；请发布 downloads…/ota/.../latest.json 或配置 AGENTOS_OTA_BASE_URL"
    }))
    .into_response()
}

async fn list_templates(State(state): State<AppState>) -> impl IntoResponse {
    Json(state.api.list_templates()).into_response()
}

async fn create_agent(
    State(state): State<AppState>,
    Json(payload): Json<CreateAgentXAgentRequest>,
) -> impl IntoResponse {
    api_response(state.api.create_agent(payload), StatusCode::CREATED)
}

async fn bind_agent(
    Path(agent_id): Path<String>,
    State(state): State<AppState>,
    Json(payload): Json<BindAgentXAgentRequest>,
) -> impl IntoResponse {
    api_response(state.api.bind_agent(&agent_id, payload), StatusCode::ACCEPTED)
}

async fn test_run_agent(
    Path(agent_id): Path<String>,
    State(state): State<AppState>,
    Json(payload): Json<TestRunAgentXAgentRequest>,
) -> impl IntoResponse {
    api_response(
        state.api.test_run_agent(&agent_id, payload),
        StatusCode::ACCEPTED,
    )
}

async fn list_runtimes(State(state): State<AppState>) -> impl IntoResponse {
    Json(state.api.list_runtimes()).into_response()
}

async fn register_runtime(
    State(state): State<AppState>,
    Json(payload): Json<RegisterAgentXRuntimeRequest>,
) -> impl IntoResponse {
    api_response(state.api.register_runtime(payload), StatusCode::CREATED)
}

async fn record_heartbeat(
    Path(runtime_id): Path<String>,
    State(state): State<AppState>,
    Json(payload): Json<AgentXRuntimeHeartbeatRequest>,
) -> impl IntoResponse {
    api_response(
        state.api.record_heartbeat(&runtime_id, payload),
        StatusCode::ACCEPTED,
    )
}

async fn record_runtime_evidence(
    Path(runtime_id): Path<String>,
    State(state): State<AppState>,
    Json(payload): Json<RecordAgentXEvidenceRequest>,
) -> impl IntoResponse {
    api_response(
        state.api.record_runtime_evidence(&runtime_id, payload),
        StatusCode::ACCEPTED,
    )
}

async fn runtime_evidence(
    Path(runtime_id): Path<String>,
    State(state): State<AppState>,
) -> impl IntoResponse {
    api_response(state.api.runtime_evidence(&runtime_id), StatusCode::OK)
}

async fn create_run(
    State(state): State<AppState>,
    Json(payload): Json<CreateAgentXRunRequest>,
) -> impl IntoResponse {
    api_response(state.api.create_run(payload), StatusCode::ACCEPTED)
}

async fn get_run(
    Path(run_id): Path<String>,
    State(state): State<AppState>,
) -> impl IntoResponse {
    api_response(state.api.get_run(&run_id), StatusCode::OK)
}

/// POST /api/v1/ax/chat — applet 对话入口
/// 调 RuntimeShell::reply_once_ex，LLM 未配置时返回友好提示，不 panic。
async fn chat(
    State(state): State<AppState>,
    Json(payload): Json<ChatRequest>,
) -> impl IntoResponse {
    let history: Vec<(bool, String)> = payload.history.into_iter().take(20).collect();
    let reply = state
        .shell
        .reply_once_ex(&payload.message, &history, ApprovalDecision::None)
        .await
        .text;
    Json(ChatResponse { reply }).into_response()
}

/// GET /api/v1/ax/llm-config — applet 设置表单读当前 LLM 配置（绝不回显 api_key）。
/// 兼容旧 UI：映射当前 enabled profile。
async fn get_llm_config(State(state): State<AppState>) -> impl IntoResponse {
    let st = llm_profiles::status(&state.storage_path);
    Json(LlmConfigStatus {
        configured: st.configured,
        protocol: st.protocol,
        base_url: st.base_url,
        model: st.model,
        has_api_key: st.has_credential,
    })
    .into_response()
}

/// POST /api/v1/ax/llm-config — 兼容旧表单：upsert + enable default profile。
async fn set_llm_config(
    State(state): State<AppState>,
    Json(payload): Json<LlmConfigRequest>,
) -> impl IntoResponse {
    if payload.base_url.trim().is_empty() || payload.model.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "base_url 与 model 必填" })),
        )
            .into_response();
    }
    let id = llm_profiles::status(&state.storage_path)
        .enabled_profile_id
        .unwrap_or_else(|| "default".into());
    match llm_profiles::upsert_profile(
        &state.storage_path,
        UpsertProfileRequest {
            id: id.clone(),
            name: id.clone(),
            preset_id: None,
            protocol: Some(payload.protocol.trim().to_string()),
            base_url: Some(payload.base_url.trim().to_string()),
            model: Some(payload.model.trim().to_string()),
            auth: Some("api_key".into()),
            api_key: Some(payload.api_key.trim().to_string()),
            oauth: None,
            enable: true,
        },
    ) {
        Ok(_) => {
            state.shell.reload_llm();
            let st = llm_profiles::status(&state.storage_path);
            Json(serde_json::json!({
                "status": "ok",
                "configured": st.configured,
                "has_credential": st.has_credential,
                "profile_id": id
            }))
            .into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
    }
}

async fn llm_status(State(state): State<AppState>) -> impl IntoResponse {
    Json(llm_profiles::status(&state.storage_path)).into_response()
}

async fn llm_presets() -> impl IntoResponse {
    Json(llm_profiles::builtin_presets()).into_response()
}

async fn llm_profiles_list(State(state): State<AppState>) -> impl IntoResponse {
    Json(llm_profiles::list_profiles(&state.storage_path)).into_response()
}

async fn llm_profiles_upsert(
    State(state): State<AppState>,
    Json(payload): Json<UpsertProfileRequest>,
) -> impl IntoResponse {
    match llm_profiles::upsert_profile(&state.storage_path, payload) {
        Ok(v) => {
            state.shell.reload_llm();
            Json(v).into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
    }
}

async fn llm_profile_enable(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> impl IntoResponse {
    match llm_profiles::enable_profile(&state.storage_path, &id) {
        Ok(_) => {
            state.shell.reload_llm();
            Json(serde_json::json!({ "status": "ok", "enabled": id })).into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
    }
}

async fn llm_profile_delete(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> impl IntoResponse {
    match llm_profiles::delete_profile(&state.storage_path, &id) {
        Ok(()) => {
            state.shell.reload_llm();
            Json(serde_json::json!({ "status": "ok", "deleted": id })).into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct LlmTestRequest {
    #[serde(default)]
    profile_id: Option<String>,
}

async fn llm_test(
    State(state): State<AppState>,
    Json(payload): Json<LlmTestRequest>,
) -> impl IntoResponse {
    match llm_profiles::test_profile(&state.storage_path, payload.profile_id.as_deref()).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => {
            let code = if e.contains("profile_not_found") || e.contains("LoginRequired") {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::BAD_GATEWAY
            };
            (code, Json(serde_json::json!({ "ok": false, "error": e }))).into_response()
        }
    }
}

#[derive(Debug, Deserialize)]
struct LlmOauthProfileReq {
    profile_id: String,
}

/// Start oauth login: device code + **login_url** for browser (CC Switch / Grok style).
async fn llm_oauth_login(
    State(state): State<AppState>,
    Json(payload): Json<LlmOauthProfileReq>,
) -> impl IntoResponse {
    match llm_profiles::oauth_login_start(&state.storage_path, &payload.profile_id) {
        Ok(v) => {
            // soft not-provisioned still returns body with login_url for UI to open
            let st = v.get("status").and_then(|s| s.as_str()).unwrap_or("");
            if st == "oauth_not_provisioned" {
                return (StatusCode::SERVICE_UNAVAILABLE, Json(v)).into_response();
            }
            Json(v).into_response()
        }
        Err(e) if e.contains("oauth_not_provisioned") => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "oauth_not_provisioned",
                "status": "oauth_not_provisioned",
                "message": e,
            })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
    }
}

/// Poll device-code token after browser approval.
async fn llm_oauth_poll(
    State(state): State<AppState>,
    Json(payload): Json<LlmOauthProfileReq>,
) -> impl IntoResponse {
    match llm_profiles::oauth_login_poll(&state.storage_path, &payload.profile_id) {
        Ok(v) => {
            if v.get("logged_in").and_then(|x| x.as_bool()) == Some(true) {
                state.shell.reload_llm();
            }
            Json(v).into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e, "status": "error" })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct LlmOauthCompleteReq {
    profile_id: String,
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_at: Option<String>,
}

async fn llm_oauth_complete(
    State(state): State<AppState>,
    Json(payload): Json<LlmOauthCompleteReq>,
) -> impl IntoResponse {
    match complete_oauth_login(
        &state.storage_path,
        &payload.profile_id,
        &payload.access_token,
        payload.refresh_token.as_deref(),
        payload.expires_at.as_deref(),
    ) {
        Ok(()) => {
            state.shell.reload_llm();
            Json(serde_json::json!({ "status": "ok", "logged_in": true })).into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
    }
}

async fn llm_oauth_logout(
    State(state): State<AppState>,
    Json(payload): Json<LlmOauthProfileReq>,
) -> impl IntoResponse {
    match logout_oauth(&state.storage_path, &payload.profile_id) {
        Ok(()) => {
            state.shell.reload_llm();
            Json(serde_json::json!({ "status": "ok", "logged_in": false })).into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
    }
}

/// POST /api/v1/ax/notify — daemon 主动推一条消息到所有已连接的 applet popup。
/// 没有订阅者时广播返回 Err（无接收端），按「已接收 0 个 applet」处理，不报错。
async fn notify(
    State(state): State<AppState>,
    Json(payload): Json<NotifyRequest>,
) -> impl IntoResponse {
    let receivers = state.push_tx.send(payload.text).unwrap_or(0);
    Json(serde_json::json!({ "status": "ok", "delivered_to": receivers })).into_response()
}

/// GET /api/v1/ax/push — applet 经 SSE 订阅 daemon 主动推送，实时把 agent 消息显示到 popup。
async fn push_stream(
    State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = state.push_tx.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(|item| match item {
        Ok(text) => Some(Ok(Event::default().data(text))),
        // 订阅者滞后（lagged）丢了若干旧消息：跳过，不断流。
        Err(_) => None,
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

// ─── 产能数据端点（WP-3a #15）────────────────────────────────────────────────

/// 从 runtime_credential JSON 串提取 principal_id，规范为 `agent:<uuid>` 格式。
/// 返回 None 表示凭据缺失或 agent_id 字段空。
fn extract_principal_id(rc_json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(rc_json).ok()?;
    let agent_id = v.get("agent_id").and_then(|x| x.as_str()).unwrap_or("");
    if agent_id.is_empty() {
        return None;
    }
    // agent_id 三种形态：
    //   ① 裸 UUID → 补 agent: 前缀
    //   ② agent:<uuid> → 直接用
    //   ③ AGIN 串（含多个 :，如 agentnet:agnt-…）→ 不是 principal_id，返 None
    if agent_id.starts_with("agent:") {
        Some(agent_id.to_string())
    } else if agent_id.contains(':') {
        // AGIN 串，不是 principal_id
        None
    } else {
        Some(format!("agent:{agent_id}"))
    }
}

/// `agent:<uuid>` → path-safe 编码（`:` → `%3A`，UUID 字符均合法无需编码）。
fn encode_principal_id_for_path(pid: &str) -> String {
    pid.replace(':', "%3A")
}

/// GET /api/v1/ax/capacity — 读本机凭据，代理查树根订阅权益 + 本月用量，合并返回。
/// 凭据缺失或树根查询失败均降级返回（200），不 500，不透出树根 error body。
async fn get_capacity(State(state): State<AppState>) -> impl IntoResponse {
    // 订阅/产能仅主账号可见（访客无权益查询）
    if let Err((code, msg)) = require_main_session(&state.storage_path) {
        return (code, Json(serde_json::json!({"error": msg}))).into_response();
    }
    // ① 读凭据 + 提取 principal_id
    let rc_json = product_agentx::registration::read_runtime_credential_plaintext(&state.storage_path);
    let principal_id = rc_json.as_deref().and_then(extract_principal_id);

    let Some(pid) = principal_id else {
        return Json(serde_json::json!({
            "subscription_active": false,
            "reason": "no_credential",
        }))
        .into_response();
    };

    // ② 树根 base URL
    let root_base = std::env::var("ROOT_IDENTITY_BASE_URL")
        .unwrap_or_else(|_| "https://api.agentnet.ink".to_string());
    let root_base = root_base.trim_end_matches('/').to_string();

    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .no_proxy()
        .build()
    {
        Ok(c) => c,
        Err(_) => {
            return Json(serde_json::json!({
                "principal_id": pid,
                "subscription_active": false,
                "reason": "upstream_error",
            }))
            .into_response();
        }
    };

    // ③-a  entitlements/check?principal_id={pid}（query param，url-encode `:` → %3A）
    let pid_encoded = encode_principal_id_for_path(&pid);
    let entitlements_url = format!(
        "{}/api/v1/entitlements/check?principal_id={}",
        root_base, pid_encoded
    );
    let ent_value: Option<serde_json::Value> = async {
        let resp = client.get(&entitlements_url).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.json::<serde_json::Value>().await.ok()
    }
    .await;

    // ③-b  consumption-wallet/{pid_encoded}/usage（path 参数，`:` → %3A）
    let usage_url = format!(
        "{}/api/v1/consumption-wallet/{}/usage",
        root_base, pid_encoded
    );
    let usage_value: Option<serde_json::Value> = async {
        let resp = client.get(&usage_url).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.json::<serde_json::Value>().await.ok()
    }
    .await;

    // ④ 合并响应（脱敏：不透出树根 error body）
    let merged = build_capacity_response(&pid, ent_value.as_ref(), usage_value.as_ref());
    Json(merged).into_response()
}

/// 纯函数：合并 entitlements + usage 两份树根响应，构造 applet 友好 JSON。
/// 两份均可为 None（降级），不透出原始 error body。
fn build_capacity_response(
    principal_id: &str,
    ent: Option<&serde_json::Value>,
    usage: Option<&serde_json::Value>,
) -> serde_json::Value {
    let subscription_active = ent
        .and_then(|v| v.get("active"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let balance_micros: i64 = ent
        .and_then(|v| v.get("balance_micros"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    let balance: f64 = ent
        .and_then(|v| v.get("balance"))
        .and_then(|v| v.as_f64())
        .unwrap_or(balance_micros as f64 / 1_000_000.0);

    let ent_reason = ent
        .and_then(|v| v.get("reason"))
        .and_then(|v| v.as_str())
        .unwrap_or("ok")
        .to_string();

    let period_debited_micros: i64 = usage
        .and_then(|v| v.get("period_debited_micros"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    let period_credited_micros: i64 = usage
        .and_then(|v| v.get("period_credited_micros"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    let reason = if ent.is_none() && usage.is_none() {
        "upstream_error"
    } else if ent.is_none() || usage.is_none() {
        "partial_upstream_error"
    } else {
        &ent_reason
    };

    serde_json::json!({
        "principal_id": principal_id,
        "subscription_active": subscription_active,
        "balance": balance,
        "balance_micros": balance_micros,
        "period_debited_micros": period_debited_micros,
        "period_credited_micros": period_credited_micros,
        "reason": reason,
    })
}

fn api_response<T: serde::Serialize>(
    result: Result<T, AgentXApiError>,
    success_status: StatusCode,
) -> axum::response::Response {
    match result {
        Ok(value) => (success_status, Json(value)).into_response(),
        Err(error) => {
            let status = match error {
                AgentXApiError::BadRequest(_) => StatusCode::BAD_REQUEST,
                AgentXApiError::NotFound(_) => StatusCode::NOT_FOUND,
                AgentXApiError::Conflict(_) => StatusCode::CONFLICT,
            };
            (status, Json(error.api_error())).into_response()
        }
    }
}

// ─── Live View Phase A ───────────────────────────────────────────────────────

/// GET /api/v1/ax/live-view/active — 当前场景图快照（视口只信 graph，禁止业务拼页）。
async fn live_view_active(State(state): State<AppState>) -> impl IntoResponse {
    let store = product_agentx::live_view::LiveViewStore::open(state.storage_path.clone());
    match store.active() {
        Ok(snap) => Json(serde_json::json!({
            "ok": true,
            "scene_id": snap.scene_id,
            "rev": snap.rev,
            "updated_at": snap.updated_at,
            "viewport_attached": snap.viewport_attached,
            "graph": snap.graph,
        }))
        .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// POST /api/v1/ax/live-view/heartbeat — 视口进程心跳（viewport_attached 指示）。
async fn live_view_heartbeat(State(state): State<AppState>) -> impl IntoResponse {
    let store = product_agentx::live_view::LiveViewStore::open(state.storage_path.clone());
    match store.heartbeat_viewport() {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// GET /api/v1/ax/live-view/events — 最近一次更新事件（Phase A 轮询 fanout；WS 可后续加）。
async fn live_view_events(State(state): State<AppState>) -> impl IntoResponse {
    let path = state.storage_path.join("live_view/last_event.json");
    match std::fs::read_to_string(&path) {
        Ok(raw) => match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(v) => Json(v).into_response(),
            Err(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": e.to_string() })),
            )
                .into_response(),
        },
        Err(_) => Json(serde_json::json!({
            "type": "live_view.idle",
            "message": "no events yet"
        }))
        .into_response(),
    }
}

/// POST /api/v1/ax/live-view/interaction — 人视口输入（落盘 last_interaction；可选 select_row→document）。
async fn live_view_interaction(
    State(state): State<AppState>,
    Json(body): Json<serde_json::Value>,
) -> impl IntoResponse {
    let store = product_agentx::live_view::LiveViewStore::open(state.storage_path.clone());
    let recorded = match store.record_interaction(&body) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
            )
                .into_response();
        }
    };
    // Optional auto loop: select_row → document detail (FULL harness path).
    let kind = body.get("kind").and_then(|k| k.as_str()).unwrap_or("");
    let mut graph_rev = None;
    if kind == "select_row" {
        let target = body
            .get("target")
            .and_then(|t| t.as_str())
            .unwrap_or("row");
        if let Ok(snap) = store.apply_select_row_to_document(
            target,
            &format!("Detail {target}"),
            body.get("detail")
                .and_then(|d| d.as_str())
                .unwrap_or("Selected from Live View"),
        ) {
            graph_rev = Some(snap.rev);
        }
    }
    if kind == "ask_yes" || kind == "ask_no" {
        // record only; Agent consumes last_interaction — still return ok
    }
    Json(serde_json::json!({
        "ok": true,
        "recorded": recorded,
        "graph_rev": graph_rev,
    }))
    .into_response()
}

// ─── T-PROJ-2 投影层端点 ─────────────────────────────────────────────────────

/// GET /api/v1/ax/projection/pending — 列出待人类审阅的检查点（侧栏拉取展示）。
async fn projection_pending(State(state): State<AppState>) -> impl IntoResponse {
    let store = product_agentx::projection_manager::ProjectionStore::open(state.storage_path.clone());
    match store.list_pending() {
        Ok(pending) => Json(serde_json::json!({
            "pending": pending,
            "count": pending.len(),
        })),
        Err(e) => Json(serde_json::json!({
            "pending": [],
            "count": 0,
            "error": e.to_string(),
        })),
    }
    .into_response()
}

/// GET /api/v1/ax/projection/{id} — 查询单个检查点详情（侧栏点开卡片时拉取）。
async fn projection_get(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> impl IntoResponse {
    let store = product_agentx::projection_manager::ProjectionStore::open(state.storage_path.clone());
    match store.get_checkpoint(&id) {
        Ok(cp) => Json(cp).into_response(),
        Err(e) => {
            let status = match e {
                product_agentx::projection_manager::ProjectionError::CheckpointNotFound(_) => StatusCode::NOT_FOUND,
                _ => StatusCode::BAD_REQUEST,
            };
            (status, Json(serde_json::json!({ "error": e.to_string() }))).into_response()
        }
    }
}

/// POST /api/v1/ax/projection/{id}/feedback — 人类提交审阅反馈（Approve/Reject/Modify）。
///
/// 请求体：{ "decision": "approve"|"reject"|"modify", "comment": "...", "modifications": [...], "reviewer": "..." }
/// 写入 checkpoint.human_feedback · 推送反馈回执到 daemon（经 push_tx 广播）。
async fn projection_feedback(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(payload): Json<ProjectionFeedbackRequest>,
) -> impl IntoResponse {
    let decision = match payload.decision.trim().to_lowercase().as_str() {
        "approve" | "ok" | "yes" => product_agentx::projection_manager::ReviewDecision::Approve,
        "reject" | "no" | "deny" => product_agentx::projection_manager::ReviewDecision::Reject,
        "modify" | "change" => product_agentx::projection_manager::ReviewDecision::Modify,
        other => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": "invalid_decision",
                    "supported": ["approve", "reject", "modify"],
                    "got": other,
                })),
            )
                .into_response()
        }
    };

    let feedback = product_agentx::projection_manager::HumanFeedback {
        decision,
        comment: payload.comment,
        modifications: payload
            .modifications
            .unwrap_or_default()
            .into_iter()
            .map(product_agentx::projection_manager::Modification::from)
            .collect(),
        timestamp: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        reviewer: payload.reviewer.unwrap_or_else(|| "human".to_string()),
    };

    let store = product_agentx::projection_manager::ProjectionStore::open(state.storage_path.clone());
    match store.submit_feedback(&id, feedback) {
        Ok(cp) => {
            // 广播反馈回执给 daemon / agent 进程（经现有 push_tx 通道）
            let envelope = serde_json::json!({
                "type": "projection_feedback",
                "checkpoint_id": cp.id,
                "task_id": cp.task_id,
                "decision": match cp.human_feedback.as_ref().map(|f| f.decision.clone()) {
                    Some(product_agentx::projection_manager::ReviewDecision::Approve) => "approve",
                    Some(product_agentx::projection_manager::ReviewDecision::Reject) => "reject",
                    Some(product_agentx::projection_manager::ReviewDecision::Modify) => "modify",
                    None => "unknown",
                },
            });
            let _ = state.push_tx.send(envelope.to_string());
            Json(cp).into_response()
        }
        Err(e) => {
            let status = match e {
                product_agentx::projection_manager::ProjectionError::CheckpointNotFound(_) => StatusCode::NOT_FOUND,
                _ => StatusCode::BAD_REQUEST,
            };
            (status, Json(serde_json::json!({ "error": e.to_string() }))).into_response()
        }
    }
}

/// POST /api/v1/ax/projection/notify — daemon/agent 推送一个检查点事件到所有已连接侧栏。
///
/// 请求体：{ "checkpoint_id": "cp_xxx", "task_id": "...", "summary": "...", "payload_type": "text" }
/// 广播为 JSON 信封到 push_tx · 侧栏 SSE 订阅 /push 接收并按 type 字段分发。
async fn projection_notify(
    State(state): State<AppState>,
    Json(payload): Json<ProjectionNotifyRequest>,
) -> impl IntoResponse {
    let envelope = serde_json::json!({
        "type": "checkpoint",
        "checkpoint_id": payload.checkpoint_id,
        "task_id": payload.task_id,
        "summary": payload.summary,
        "payload_type": payload.payload_type,
        "requires_review": payload.requires_review.unwrap_or(true),
    });
    let receivers = state.push_tx.send(envelope.to_string()).unwrap_or(0);
    Json(serde_json::json!({ "status": "ok", "delivered_to": receivers })).into_response()
}

#[derive(Debug, Deserialize)]
struct ProjectionFeedbackRequest {
    decision: String,
    comment: Option<String>,
    modifications: Option<Vec<ProductAgentXModification>>,
    /// 反馈提供者（人类用户 ID·可选·缺省 "human"）。
    reviewer: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProductAgentXModification {
    target: String,
    instruction: String,
    #[serde(default)]
    expected_value: Option<serde_json::Value>,
}

impl From<ProductAgentXModification> for product_agentx::projection_manager::Modification {
    fn from(m: ProductAgentXModification) -> Self {
        Self {
            target: m.target,
            instruction: m.instruction,
            expected_value: m.expected_value,
        }
    }
}

#[derive(Debug, Deserialize)]
struct ProjectionNotifyRequest {
    checkpoint_id: String,
    task_id: String,
    summary: String,
    payload_type: String,
    requires_review: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    fn test_state() -> AppState {
        let storage_path = PathBuf::from("/tmp/agentx-api-test");
        let (push_tx, _) = broadcast::channel::<String>(PUSH_CHANNEL_CAPACITY);
        AppState {
            api: AgentXApiService::new(),
            shell: Arc::new(RuntimeShell::new(storage_path.clone())),
            push_tx,
            storage_path,
        }
    }

    #[tokio::test]
    async fn agentx_router_exposes_required_backend_closure_routes() {
        let app = agentx_router(test_state());
        for path in [
            "/health",
            "/api/v1/ax/templates",
            "/api/v1/ax/ota/updates?product=agentx-runtime&current_build=0",
            "/api/v1/ax/runtimes",
        ] {
            let response = app
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_ne!(response.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }

    // ─── capacity 端点单测 ────────────────────────────────────────────────────

    /// principal_id 规范化：裸 UUID → `agent:<uuid>`
    #[test]
    fn test_extract_principal_id_bare_uuid() {
        let uuid = "550e8400-e29b-41d4-a716-446655440000";
        let rc = serde_json::json!({ "agent_id": uuid, "api_key": "k", "api_secret": "s", "credential_ref": "c", "organization_id": "o" });
        let result = extract_principal_id(&rc.to_string());
        assert_eq!(result, Some(format!("agent:{uuid}")));
    }

    /// principal_id 规范化：已带 `agent:` 前缀 → 原样返回
    #[test]
    fn test_extract_principal_id_already_prefixed() {
        let pid = "agent:550e8400-e29b-41d4-a716-446655440000";
        let rc = serde_json::json!({ "agent_id": pid, "api_key": "k", "api_secret": "s", "credential_ref": "c", "organization_id": "o" });
        let result = extract_principal_id(&rc.to_string());
        assert_eq!(result, Some(pid.to_string()));
    }

    /// principal_id 规范化：AGIN 串（含多个 `:`）→ None（fallback card，不当 principal_id）
    #[test]
    fn test_extract_principal_id_agin_string_returns_none() {
        let rc = serde_json::json!({ "agent_id": "agentnet:agnt-abc123:xyz", "api_key": "k", "api_secret": "s", "credential_ref": "c", "organization_id": "o" });
        let result = extract_principal_id(&rc.to_string());
        assert_eq!(result, None);
    }

    /// principal_id 规范化：agent_id 空 → None
    #[test]
    fn test_extract_principal_id_empty_returns_none() {
        let rc = serde_json::json!({ "agent_id": "", "api_key": "k", "api_secret": "s", "credential_ref": "c", "organization_id": "o" });
        let result = extract_principal_id(&rc.to_string());
        assert_eq!(result, None);
    }

    /// `:` 编码：`agent:<uuid>` → path-safe 格式
    #[test]
    fn test_encode_principal_id_for_path() {
        let pid = "agent:550e8400-e29b-41d4-a716-446655440000";
        assert_eq!(
            encode_principal_id_for_path(pid),
            "agent%3A550e8400-e29b-41d4-a716-446655440000"
        );
    }

    /// 合并响应：给定两份完整 mock JSON → 断言字段正确，无 upstream error body 泄露
    #[test]
    fn test_build_capacity_response_full() {
        let ent = serde_json::json!({
            "principal_id": "agent:abc",
            "active": true,
            "balance_micros": 4_500_000i64,
            "balance": 4.5,
            "reason": "ok"
        });
        let usage = serde_json::json!({
            "principal_id": "agent:abc",
            "balance_micros": 4_500_000i64,
            "period_debited_micros": 500_000i64,
            "period_credited_micros": 5_000_000i64,
        });
        let result = build_capacity_response("agent:abc", Some(&ent), Some(&usage));
        assert_eq!(result["principal_id"], "agent:abc");
        assert_eq!(result["subscription_active"], true);
        assert_eq!(result["balance_micros"], 4_500_000i64);
        assert!((result["balance"].as_f64().unwrap() - 4.5).abs() < 1e-9);
        assert_eq!(result["period_debited_micros"], 500_000i64);
        assert_eq!(result["period_credited_micros"], 5_000_000i64);
        assert_eq!(result["reason"], "ok");
        // 脱敏：不含树根 error body 或原始结构
        assert!(result.get("error").is_none());
        assert!(result.get("data").is_none());
    }

    /// 合并响应：两个上游均失败 → upstream_error，不 500
    #[test]
    fn test_build_capacity_response_both_upstream_fail() {
        let result = build_capacity_response("agent:abc", None, None);
        assert_eq!(result["subscription_active"], false);
        assert_eq!(result["reason"], "upstream_error");
        assert_eq!(result["balance_micros"], 0i64);
    }

    /// 合并响应：仅 usage 失败 → partial_upstream_error，subscription 仍正确
    #[test]
    fn test_build_capacity_response_usage_fail() {
        let ent = serde_json::json!({ "active": true, "balance_micros": 1_000_000i64, "balance": 1.0, "reason": "ok" });
        let result = build_capacity_response("agent:abc", Some(&ent), None);
        assert_eq!(result["subscription_active"], true);
        assert_eq!(result["period_debited_micros"], 0i64);
        assert_eq!(result["reason"], "partial_upstream_error");
    }

    /// 凭据缺失路径：/api/v1/ax/capacity 返回 200 + subscription_active=false
    #[tokio::test]
    async fn test_capacity_route_no_credential_returns_200() {
        // 产能查询仅主账号可见（require_main_session）：须先 seed Main 会话，
        // 否则访客被 403 拦住走不到 no_credential 分支（2026-08-04 对齐门禁）。
        // temp 目录无 runtime credential → read_runtime_credential_plaintext 返 None → 降级。
        let (state, _temp) = test_state_with_temp_dir();
        let mut sess = product_agentx::human_session::HumanSession::guest();
        sess.role = product_agentx::human_session::SessionRole::Main;
        sess.principal_id = Some("human:capacity-test".into());
        product_agentx::human_session::save_session(&state.storage_path, &sess).unwrap();
        let app = agentx_router(state);
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/ax/capacity")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["subscription_active"], false);
        assert_eq!(json["reason"], "no_credential");
        // 不含 500 或任何 error body
        assert!(json.get("error").is_none());
    }

    // ─── T-PROJ-2 投影层端点单测 ───────────────────────────────────────────────

    /// 用临时目录构造独立 test_state（避免测试间共享 /tmp/agentx-api-test）。
    fn test_state_with_temp_dir() -> (AppState, tempfile::TempDir) {
        let temp = tempfile::tempdir().expect("create temp dir");
        let storage_path = temp.path().to_path_buf();
        let (push_tx, _) = broadcast::channel::<String>(PUSH_CHANNEL_CAPACITY);
        let state = AppState {
            api: AgentXApiService::new(),
            shell: Arc::new(RuntimeShell::new(storage_path.clone())),
            push_tx,
            storage_path,
        };
        (state, temp)
    }

    /// 投影端点路由可达：4 个新路由都不返回 404。
    #[tokio::test]
    async fn test_projection_routes_not_404() {
        let (state, _temp) = test_state_with_temp_dir();
        let app = agentx_router(state);
        // GET /pending
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/ax/projection/pending")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(resp.status(), StatusCode::NOT_FOUND);

        // POST /notify
        let notify_body = serde_json::json!({
            "checkpoint_id": "cp_test",
            "task_id": "task_test",
            "summary": "test summary",
            "payload_type": "text",
        });
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/ax/projection/notify")
                    .header("content-type", "application/json")
                    .body(Body::from(notify_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(resp.status(), StatusCode::NOT_FOUND);
    }

    /// 端到端：先在 ProjectionStore 创建 checkpoint → GET /pending 列出 →
    /// POST /feedback 提交反馈 → 再次 GET /pending 不再列出。
    #[tokio::test]
    async fn test_projection_pending_feedback_e2e() {
        let (state, _temp) = test_state_with_temp_dir();

        // ① 直接通过 ProjectionStore 创建一个待审阅 checkpoint
        let store = product_agentx::projection_manager::ProjectionStore::open(state.storage_path.clone());
        let cp = store
            .checkpoint(
                "task_e2e",
                "agent_e2e",
                product_agentx::projection_manager::RenderPayload::Text {
                    content: "hello world".to_string(),
                },
                Some("E2E 测试摘要".to_string()),
                Some(300),
            )
            .expect("create checkpoint");
        let cp_id = cp.id.clone();

        // ② GET /pending → 应包含刚创建的 checkpoint
        let app = agentx_router(state.clone());
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/ax/projection/pending")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 65536).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let pending = json["pending"].as_array().expect("pending is array");
        assert!(pending.iter().any(|p| p["id"] == cp_id), "checkpoint should be pending");

        // ③ GET /{id} → 返回 checkpoint 详情
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/ax/projection/{cp_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 65536).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["id"], cp_id);
        assert_eq!(json["task_id"], "task_e2e");

        // ④ POST /{id}/feedback → approve
        let feedback_body = serde_json::json!({
            "decision": "approve",
            "comment": "looks good",
            "reviewer": "tester",
        });
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/ax/projection/{cp_id}/feedback"))
                    .header("content-type", "application/json")
                    .body(Body::from(feedback_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 65536).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["status"], "approved");

        // ⑤ 再次 GET /pending → 不再包含此 checkpoint
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/ax/projection/pending")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = axum::body::to_bytes(resp.into_body(), 65536).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let pending = json["pending"].as_array().expect("pending is array");
        assert!(
            !pending.iter().any(|p| p["id"] == cp_id),
            "approved checkpoint should not be pending"
        );
    }

    /// POST /feedback 对不存在的 checkpoint_id 返回 404。
    #[tokio::test]
    async fn test_projection_feedback_not_found_returns_404() {
        let (state, _temp) = test_state_with_temp_dir();
        let app = agentx_router(state);
        let feedback_body = serde_json::json!({ "decision": "approve" });
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/ax/projection/cp_nonexistent/feedback")
                    .header("content-type", "application/json")
                    .body(Body::from(feedback_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    /// POST /feedback 对非法 decision 返回 400。
    #[tokio::test]
    async fn test_projection_feedback_invalid_decision_returns_400() {
        let (state, _temp) = test_state_with_temp_dir();
        // 先创建一个 checkpoint
        let store = product_agentx::projection_manager::ProjectionStore::open(state.storage_path.clone());
        let cp = store
            .checkpoint(
                "task_invalid",
                "agent_invalid",
                product_agentx::projection_manager::RenderPayload::Text {
                    content: "test".to_string(),
                },
                None,
                None,
            )
            .unwrap();

        let app = agentx_router(state);
        let feedback_body = serde_json::json!({ "decision": "invalid_choice" });
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/ax/projection/{}/feedback", cp.id))
                    .header("content-type", "application/json")
                    .body(Body::from(feedback_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    // ─── Live View Phase A：真路径 oneshot（非合成 JSON）──────────────────────

    /// Seed LiveViewStore then oneshot GET /api/v1/ax/live-view/active — body must match store.
    #[tokio::test]
    async fn test_live_view_active_oneshot_matches_store_after_set_scene() {
        let (state, _temp) = test_state_with_temp_dir();
        let store = product_agentx::live_view::LiveViewStore::open(state.storage_path.clone());
        let graph = product_agentx::live_view::scene::graph_with_table(
            "scn_api_e2e",
            "待审批",
            vec!["id".into(), "amount".into(), "status".into()],
            vec![vec!["A-01".into(), "1200".into(), "pending".into()]],
            Some("task_api".into()),
        )
        .expect("graph_with_table");
        let seeded = store.set_scene(graph).expect("set_scene");
        assert_eq!(seeded.rev, 1);
        assert_eq!(
            product_agentx::live_view::scene::primary_content_type(&seeded.graph),
            Some("table")
        );

        let app = agentx_router(state.clone());
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/ax/live-view/active")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("read body");
        let body: serde_json::Value =
            serde_json::from_slice(&bytes).expect("json body from live-view/active");

        assert_eq!(body["ok"], true);
        assert_eq!(body["scene_id"], "scn_api_e2e");
        assert_eq!(body["rev"], 1);
        assert_eq!(body["graph"]["scene_id"], "scn_api_e2e");
        assert_eq!(body["graph"]["rev"], 1);
        assert_eq!(body["graph"]["root"]["children"][0]["type"], "table");
        // Must match store re-read (shipped path, not reimplemented)
        let store_snap = store.active().expect("store.active");
        assert_eq!(body["scene_id"], store_snap.scene_id);
        assert_eq!(body["rev"], store_snap.rev);
        assert_eq!(
            body["graph"]["root"]["children"][0]["type"],
            store_snap.graph.root.children[0].node_type
        );

        // Optional evidence dump for goal harness (when LIVE_VIEW_API_OUT set)
        if let Ok(out) = std::env::var("LIVE_VIEW_API_OUT") {
            let path = std::path::PathBuf::from(out);
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&path, serde_json::to_vec_pretty(&body).unwrap_or_default());
        }
    }

    /// list→detail: patch store then GET active again — rev and node type must advance via real route.
    #[tokio::test]
    async fn test_live_view_active_oneshot_after_patch_list_to_detail() {
        use product_agentx::live_view::scene::{graph_with_table, PatchOp, Node};

        let (state, _temp) = test_state_with_temp_dir();
        let store = product_agentx::live_view::LiveViewStore::open(state.storage_path.clone());
        let graph = graph_with_table(
            "scn_api_detail",
            "待审批",
            vec!["id".into(), "amount".into()],
            vec![vec!["A-01".into(), "1200".into()]],
            None,
        )
        .unwrap();
        store.set_scene(graph).unwrap();
        store
            .patch(
                None,
                &[
                    PatchOp {
                        op: "replace_node".into(),
                        id: Some("main_table".into()),
                        node: Some(Node {
                            id: "main_md".into(),
                            node_type: "markdown".into(),
                            slot: None,
                            props: Some(serde_json::json!({
                                "content": "## 详情 A-01\n金额 1200"
                            })),
                            children: vec![],
                        }),
                        title: None,
                    },
                    PatchOp {
                        op: "set_title".into(),
                        id: None,
                        node: None,
                        title: Some("审批详情 A-01".into()),
                    },
                ],
                Some(1),
            )
            .unwrap();

        let app = agentx_router(state);
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/ax/live-view/active")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["rev"], 2);
        assert_eq!(body["graph"]["root"]["children"][0]["type"], "markdown");
        assert_eq!(body["graph"]["title"], "审批详情 A-01");
    }

    /// GET /events after set_scene returns live_view.updated (or idle only if never written).
    #[tokio::test]
    async fn test_live_view_events_after_set_scene() {
        let (state, _temp) = test_state_with_temp_dir();
        let store = product_agentx::live_view::LiveViewStore::open(state.storage_path.clone());
        let graph = product_agentx::live_view::scene::graph_with_markdown(
            "scn_ev",
            "事件测",
            "# hi",
            None,
        )
        .unwrap();
        store.set_scene(graph).unwrap();

        let app = agentx_router(state);
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/ax/live-view/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["type"], "live_view.updated");
        assert_eq!(body["scene_id"], "scn_ev");
        assert_eq!(body["rev"], 1);
    }

    /// POST /interaction select_row → last_interaction + graph_rev document (shipped handler).
    #[tokio::test]
    async fn test_live_view_interaction_select_row_to_document() {
        use product_agentx::live_view::scene::graph_with_table;

        let (state, _temp) = test_state_with_temp_dir();
        let store = product_agentx::live_view::LiveViewStore::open(state.storage_path.clone());
        let graph = graph_with_table(
            "scn_int",
            "list",
            vec!["id".into(), "name".into()],
            vec![vec!["R1".into(), "alpha".into()]],
            None,
        )
        .unwrap();
        store.set_scene(graph).unwrap();
        assert_eq!(
            product_agentx::live_view::scene::primary_content_type(&store.active().unwrap().graph),
            Some("table")
        );

        let app = agentx_router(state.clone());
        let body = serde_json::json!({
            "kind": "select_row",
            "target": "R1",
            "detail": "from API oneshot"
        });
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/ax/live-view/interaction")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let out: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(out["ok"], true);
        assert!(
            out["graph_rev"].as_u64().unwrap_or(0) >= 2,
            "expected graph_rev after select_row: {out}"
        );

        let li = store
            .last_interaction()
            .unwrap()
            .expect("last_interaction written");
        assert_eq!(li["body"]["kind"], "select_row");
        assert_eq!(li["body"]["target"], "R1");

        let active = store.active().unwrap();
        assert_eq!(
            product_agentx::live_view::scene::primary_content_type(&active.graph),
            Some("document")
        );
        assert!(active.rev >= 2);
    }

    /// POST ask_yes records interaction on shipped path.
    #[tokio::test]
    async fn test_live_view_interaction_ask_yes_recorded() {
        let (state, _temp) = test_state_with_temp_dir();
        let store = product_agentx::live_view::LiveViewStore::open(state.storage_path.clone());
        store.place_ask_bar("Approve?").unwrap();

        let app = agentx_router(state);
        let body = serde_json::json!({
            "kind": "ask_yes",
            "target": "ask_main"
        });
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/ax/live-view/interaction")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let out: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(out["ok"], true);
        assert_eq!(out["recorded"]["body"]["kind"], "ask_yes");

        let li = store.last_interaction().unwrap().expect("ask recorded");
        assert_eq!(li["body"]["kind"], "ask_yes");
    }

    /// live-view routes exist (not 404).
    #[tokio::test]
    async fn test_live_view_routes_not_404() {
        let (state, _temp) = test_state_with_temp_dir();
        let app = agentx_router(state);
        for path in [
            "/api/v1/ax/live-view/active",
            "/api/v1/ax/live-view/events",
        ] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder().uri(path).body(Body::empty()).unwrap(),
                )
                .await
                .unwrap();
            assert_ne!(resp.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }
}
