use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{
        sse::{Event, KeepAlive, Sse},
        Html, IntoResponse,
    },
    routing::{get, post},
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
use product_agentx::config::{write_llm_json, LlmConfig, LlmProtocol, LlmSidecarExt};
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
    axum::serve(listener, agentx_router(state))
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
        .route("/", get(web_index))
        .route("/web", get(web_index))
        .route("/health", get(health))
        .route("/api/v1/ax/templates", get(list_templates))
        .route("/api/v1/ax/ota/updates", get(agentx_ota_updates))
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
        // ── 人会话：主账号 IM account-login / 访客 / whoami（无头·SSH 可 curl）──
        .route("/api/v1/ax/auth/main-login", post(auth_main_login))
        .route("/api/v1/ax/auth/guest", post(auth_guest))
        .route("/api/v1/ax/auth/logout", post(auth_guest))
        .route("/api/v1/ax/auth/session", get(auth_session))
        .route("/api/v1/ax/auth/office-refresh", post(auth_office_refresh))
        .route("/api/v1/ax/auth/office-unlock", post(auth_office_unlock))
        .route("/api/v1/ax/auth/session-renew", post(auth_session_renew))
        .route("/api/v1/ax/auth/visibility", get(auth_visibility))
        // 驱动（系统能力：访客可用 list；download-install 无头）
        .route("/api/v1/ax/driver/lsmod", get(driver_lsmod))
        .route("/api/v1/ax/driver/available", get(driver_available))
        .route("/api/v1/ax/driver/download-install", post(driver_download_install))
        // 成熟 OS 设置门面（系统写：访客可；Office 读：可见性过滤）
        .route("/api/v1/ax/settings/summary", get(settings_summary))
        .route("/api/v1/ax/settings/network", get(settings_network))
        .route("/api/v1/ax/settings/network/apply", post(settings_network_apply))
        .route("/api/v1/ax/settings/firewall", get(settings_firewall))
        .route("/api/v1/ax/settings/firewall/apply", post(settings_firewall_apply))
        .route("/api/v1/ax/settings/users", get(settings_users))
        .route("/api/v1/ax/settings/office", get(settings_office))
        .route("/api/v1/ax/settings/hostname", post(settings_set_hostname))
        .route("/api/v1/ax/settings/timezone", post(settings_set_timezone))
        .route("/api/v1/ax/settings/locale", get(settings_locale_get))
        .route("/api/v1/ax/settings/locale", post(settings_set_locale))
        .route("/api/v1/ax/settings/ssh", get(settings_ssh_status))
        .route("/api/v1/ax/settings/ssh/enable", post(settings_ssh_enable))
        .route("/api/v1/ax/settings/ssh/restart", post(settings_ssh_restart))
        .route("/api/v1/ax/settings/ssh/disable", post(settings_ssh_disable))
        .route("/api/v1/ax/host/addresses", get(host_addresses))
        .with_state(state)
    }

async fn settings_summary(State(state): State<AppState>) -> impl IntoResponse {
    let path = state.storage_path.clone();
    match tokio::task::spawn_blocking(move || product_agentx::os_settings::settings_summary(&path))
        .await
    {
        Ok(Ok(s)) => (
            StatusCode::OK,
            Json(serde_json::to_value(s).unwrap_or_default()),
        )
            .into_response(),
        Ok(Err(e)) => settings_err(e),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": format!("join: {e}")})),
        )
            .into_response(),
    }
}

async fn settings_network() -> impl IntoResponse {
    // 完整网络详情：interfaces + primary_ip + DNS/gateway + 健康探测
    match tokio::task::spawn_blocking(product_agentx::os_settings::network_detail).await {
        Ok(detail) => (
            StatusCode::OK,
            Json(serde_json::to_value(detail).unwrap_or_default()),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": format!("join: {e}"),
                "message": format!("读取网络详情失败：{e}")
            })),
        )
            .into_response(),
    }
}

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

async fn settings_firewall() -> impl IntoResponse {
    let text = product_agentx::os_settings::firewall_preview();
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "table": "inet agentx_fw",
            "ruleset": text,
        })),
    )
        .into_response()
}

async fn settings_firewall_apply() -> impl IntoResponse {
    match product_agentx::os_settings::firewall_apply() {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({"ok": true}))).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

async fn settings_users() -> impl IntoResponse {
    match product_agentx::os_settings::list_users_safe() {
        Ok(u) => (StatusCode::OK, Json(serde_json::to_value(u).unwrap_or_default())).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

async fn settings_office(State(state): State<AppState>) -> impl IntoResponse {
    let path = state.storage_path.clone();
    match tokio::task::spawn_blocking(move || product_agentx::os_settings::settings_summary(&path))
        .await
    {
        Ok(Ok(s)) => (
            StatusCode::OK,
            Json(serde_json::to_value(s.office).unwrap_or_default()),
        )
            .into_response(),
        Ok(Err(e)) => settings_err(e),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": format!("join: {e}")})),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct HostnameBody {
    name: String,
}

async fn settings_set_hostname(Json(body): Json<HostnameBody>) -> impl IntoResponse {
    match product_agentx::os_settings::set_hostname(&body.name) {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({"ok": true, "hostname": body.name})),
        )
            .into_response(),
        Err(e) => settings_err(e),
    }
}

#[derive(Debug, Deserialize)]
struct TimezoneBody {
    tz: String,
}

async fn settings_set_timezone(
    State(state): State<AppState>,
    Json(body): Json<TimezoneBody>,
) -> impl IntoResponse {
    match product_agentx::os_settings::set_timezone(&state.storage_path, &body.tz) {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({"ok": true, "timezone": body.tz})),
        )
            .into_response(),
        Err(e) => settings_err(e),
    }
}

async fn settings_locale_get() -> impl IntoResponse {
    let loc = product_agentx::os_settings::locale_status();
    (
        StatusCode::OK,
        Json(serde_json::to_value(loc).unwrap_or_default()),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
struct LocaleBody {
    /// 直接 locale + keymap
    locale: Option<String>,
    keymap: Option<String>,
    /// 或 language 联动（zh-CN / en）
    language: Option<String>,
}

async fn settings_set_locale(
    State(state): State<AppState>,
    Json(body): Json<LocaleBody>,
) -> impl IntoResponse {
    if let Some(lang) = body.language.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        return match product_agentx::os_settings::set_locale_from_language(
            &state.storage_path,
            lang,
        ) {
            Ok(()) => (
                StatusCode::OK,
                Json(serde_json::json!({"ok": true, "language": lang})),
            )
                .into_response(),
            Err(e) => settings_err(e),
        };
    }
    let locale = body.locale.as_deref().unwrap_or("").trim();
    let keymap = body.keymap.as_deref().unwrap_or("").trim();
    match product_agentx::os_settings::set_locale(&state.storage_path, locale, keymap) {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({"ok": true, "locale": locale, "keymap": keymap})),
        )
            .into_response(),
        Err(e) => settings_err(e),
    }
}

async fn settings_network_apply(
    State(state): State<AppState>,
    Json(body): Json<product_agentx::os_settings::NetworkApplyRequest>,
) -> impl IntoResponse {
    match product_agentx::os_settings::apply_network(&state.storage_path, body.into()) {
        Ok(path) => (
            StatusCode::OK,
            Json(serde_json::json!({"ok": true, "path": path.display().to_string()})),
        )
            .into_response(),
        Err(e) => settings_err(e),
    }
}

async fn settings_ssh_status() -> impl IntoResponse {
    // 产品 SSH 页聚合：状态 + IP + 默认账号 + 连接命令
    match tokio::task::spawn_blocking(product_agentx::os_settings::ssh_product_view).await {
        Ok(s) => (
            StatusCode::OK,
            Json(serde_json::to_value(s).unwrap_or_default()),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": format!("join: {e}"),
                "message": format!("读取 SSH 状态失败：{e}")
            })),
        )
            .into_response(),
    }
}

async fn settings_ssh_enable() -> impl IntoResponse {
    match tokio::task::spawn_blocking(product_agentx::os_settings::ssh_enable).await {
        Ok(Ok(s)) => {
            // 返回产品视图，便于 UI 一页刷新
            let view = product_agentx::os_settings::ssh_product_view();
            let mut v = serde_json::to_value(view).unwrap_or_default();
            if let Some(obj) = v.as_object_mut() {
                obj.insert("unit".into(), serde_json::json!(s.unit));
                obj.insert("active".into(), serde_json::json!(s.active));
            }
            (StatusCode::OK, Json(v)).into_response()
        }
        Ok(Err(e)) => settings_err(e),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": format!("join: {e}"),
                "message": format!("启用 SSH 失败：{e}")
            })),
        )
            .into_response(),
    }
}

async fn settings_ssh_restart() -> impl IntoResponse {
    match tokio::task::spawn_blocking(product_agentx::os_settings::ssh_restart).await {
        Ok(Ok(_s)) => {
            let view = product_agentx::os_settings::ssh_product_view();
            (
                StatusCode::OK,
                Json(serde_json::to_value(view).unwrap_or_default()),
            )
                .into_response()
        }
        Ok(Err(e)) => settings_err(e),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": format!("join: {e}"),
                "message": format!("重启 SSH 失败：{e}")
            })),
        )
            .into_response(),
    }
}

async fn settings_ssh_disable() -> impl IntoResponse {
    match product_agentx::os_settings::ssh_disable() {
        Ok(s) => (StatusCode::OK, Json(serde_json::to_value(s).unwrap_or_default())).into_response(),
        Err(e) => settings_err(e),
    }
}

fn settings_err(e: product_agentx::os_settings::OsSettingsError) -> axum::response::Response {
    use product_agentx::os_settings::OsSettingsError;
    let code = match &e {
        OsSettingsError::Forbidden(_) => StatusCode::FORBIDDEN,
        OsSettingsError::Msg(_) => StatusCode::BAD_REQUEST,
    };
    let msg = e.to_string();
    (
        code,
        Json(serde_json::json!({
            "error": msg,
            "message": msg,
        })),
    )
        .into_response()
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
            let view = SessionPublicView::from(&session);
            (StatusCode::OK, Json(serde_json::to_value(view).unwrap_or_default())).into_response()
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

/// GET / · GET /web — 服务器版 Web 控制台（对话 + 投影审阅）。
/// 单文件 HTML（含内嵌 CSS+JS）编译进 binary · 无外部依赖 · 无 Node.js 构建链。
/// 桌面版用 COSMIC 侧栏·服务器版用此 Web 页面覆盖人机交互入口。
async fn web_index() -> Html<&'static str> {
    Html(include_str!("web/index.html"))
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

async fn agentx_ota_updates(Query(query): Query<OtaUpdateQuery>) -> impl IntoResponse {
    let product = query
        .product
        .unwrap_or_else(|| "agentx-runtime".to_string());
    let product = match product.trim().to_ascii_lowercase().as_str() {
        "" | "agentx" | "agentx-runtime" => "agentx-runtime",
        "agentx-api" => "agentx-api",
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": "unsupported_product",
                    "supported_products": ["agentx-runtime", "agentx-api"]
                })),
            )
                .into_response();
        }
    };
    let prefix = if product == "agentx-api" {
        "AGENTX_API"
    } else {
        "AGENTX"
    };
    let latest_version = env::var(format!("{prefix}_LATEST_VERSION"))
        .or_else(|_| env::var(format!("{prefix}_UPDATE_VERSION")))
        .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string());
    let latest_build = env::var(format!("{prefix}_LATEST_BUILD"))
        .or_else(|_| env::var(format!("{prefix}_UPDATE_BUILD")))
        .ok()
        .and_then(|value| value.trim().parse::<i64>().ok())
        .unwrap_or(1);
    let download_url = env::var(format!("{prefix}_LATEST_DOWNLOAD_URL"))
        .or_else(|_| env::var(format!("{prefix}_UPDATE_URL")))
        .ok();
    let checksum = env::var(format!("{prefix}_LATEST_SHA256"))
        .or_else(|_| env::var(format!("{prefix}_UPDATE_SHA256")))
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let current_build = query.current_build.unwrap_or(0);
    let current_version = query.current_version.unwrap_or_default();
    let update_available = latest_build > current_build
        || (!current_version.is_empty()
            && latest_version != current_version
            && latest_build >= current_build);
    let blocked_reason = if update_available && checksum.is_none() {
        Some("missing_update_sha256")
    } else {
        None
    };

    Json(serde_json::json!({
        "schema_version": "agentnet.ota_update.v1",
        "product": product,
        "service_class_id": "agentx",
        "release_package_id": "agentx-standard-package",
        "platform": query.platform.unwrap_or_else(|| "server".to_string()),
        "channel": query.channel.unwrap_or_else(|| "stable".to_string()),
        "current": {
            "version": if current_version.is_empty() { None::<String> } else { Some(current_version) },
            "build_number": current_build
        },
        "latest": {
            "version": latest_version,
            "build_number": latest_build,
            "download_url": if update_available && blocked_reason.is_none() { download_url } else { None },
            "checksum_sha256": checksum
        },
        "update_available": update_available && blocked_reason.is_none(),
        "blocked": blocked_reason.is_some(),
        "blocked_reason": blocked_reason,
        "services": ["agentx-api.service", "com.agentnet.agentx.service"],
        "rollout": {
            "strategy": "runtime_staged_percentage",
            "phases": ["notify", "policy_precheck", "download", "quiesce", "apply", "heartbeat_verify", "rollback_if_failed"],
            "user_prompt": "admin_approval_required",
            "default_percentage": 10
        },
        "safety": {
            "prechecks": ["policy_gate", "no_active_high_risk_execution", "disk_space", "sha256", "signature_or_unsigned_declared"],
            "rollback": "previous_runtime_release_symlink"
        }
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
async fn get_llm_config(State(state): State<AppState>) -> impl IntoResponse {
    match LlmConfig::load_from_sidecar(&state.storage_path) {
        Some(cfg) => Json(LlmConfigStatus {
            configured: !cfg.base_url.trim().is_empty() && !cfg.model.trim().is_empty(),
            protocol: cfg.protocol.label().to_string(),
            base_url: cfg.base_url,
            model: cfg.model,
            has_api_key: !cfg.api_key.trim().is_empty(),
        }),
        None => Json(LlmConfigStatus {
            configured: false,
            protocol: "openai_chat".to_string(),
            base_url: String::new(),
            model: String::new(),
            has_api_key: false,
        }),
    }
    .into_response()
}

/// POST /api/v1/ax/llm-config — applet 设置表单写 LLM 配置。
/// 写 `<home>/llm.json`（0600 原子）→ `shell.reload_llm()` 清缓存 → 下条消息即用新配置。
async fn set_llm_config(
    State(state): State<AppState>,
    Json(payload): Json<LlmConfigRequest>,
) -> impl IntoResponse {
    let protocol = match payload.protocol.trim() {
        "openai_chat" => LlmProtocol::OpenAiChat,
        "openai_responses" => LlmProtocol::OpenAiResponses,
        "anthropic" => LlmProtocol::Anthropic,
        other => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": "unsupported_protocol",
                    "supported": ["openai_chat", "openai_responses", "anthropic"],
                    "got": other,
                })),
            )
                .into_response()
        }
    };
    if payload.base_url.trim().is_empty() || payload.model.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "base_url 与 model 必填" })),
        )
            .into_response();
    }

    let cfg = LlmConfig {
        protocol,
        base_url: payload.base_url.trim().to_string(),
        api_key: payload.api_key.trim().to_string(),
        model: payload.model.trim().to_string(),
        ..Default::default()
    };

    if let Err(e) = write_llm_json(&state.storage_path, &cfg) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("写 llm.json 失败：{e}") })),
        )
            .into_response();
    }
    // 清 per-scenario LLM 客户端缓存 → 下次 reply_once_ex 用新配置重建（无需重启）。
    state.shell.reload_llm();

    Json(serde_json::json!({ "status": "ok", "configured": true })).into_response()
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
        .unwrap_or_else(|_| "http://192.0.2.1:18130".to_string());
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
        // storage_path 指向不存在路径 → read_runtime_credential_plaintext 返 None → 降级
        let app = agentx_router(test_state());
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
}
