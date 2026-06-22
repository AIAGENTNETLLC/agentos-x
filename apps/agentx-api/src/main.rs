use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse,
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
        .route("/health", get(health))
        .route("/api/v1/ax/templates", get(list_templates))
        .route("/api/v1/ax/ota/updates", get(agentx_ota_updates))
        .route("/api/v1/ax/agents", post(create_agent))
        .route("/api/v1/ax/agents/{agent_id}/bind", post(bind_agent))
        .route(
            "/api/v1/ax/agents/{agent_id}/test-run",
            post(test_run_agent),
        )
        .route(
            "/api/v1/ax/runtimes",
            get(list_runtimes).post(register_runtime),
        )
        .route(
            "/api/v1/ax/runtimes/{runtime_id}/heartbeat",
            post(record_heartbeat),
        )
        .route(
            "/api/v1/ax/runtimes/{runtime_id}/evidence",
            get(runtime_evidence).post(record_runtime_evidence),
        )
        .route("/api/v1/ax/runs", post(create_run))
        .route("/api/v1/ax/runs/{run_id}", get(get_run))
        // ── 对话端点：applet 通过此端点连 AgentX LLM 对话 ──
        .route("/api/v1/ax/chat", post(chat))
        // ── LLM 配置：applet 设置表单读/写 llm.json（写后即时 reload） ──
        .route("/api/v1/ax/llm-config", get(get_llm_config).post(set_llm_config))
        // ── 主动推送：daemon POST /notify 广播 → applet GET /push (SSE) 订阅 ──
        .route("/api/v1/ax/notify", post(notify))
        .route("/api/v1/ax/push", get(push_stream))
        .with_state(state)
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
}
