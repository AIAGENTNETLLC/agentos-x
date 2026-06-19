use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use product_agentx::api::{
    AgentXApiError, AgentXApiService, AgentXRuntimeHeartbeatRequest, BindAgentXAgentRequest,
    CreateAgentXAgentRequest, CreateAgentXRunRequest, RecordAgentXEvidenceRequest,
    RegisterAgentXRuntimeRequest, TestRunAgentXAgentRequest,
};
use serde::Deserialize;
use std::{env, net::SocketAddr};

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let bind_addr = bind_addr_from_env();
    let listener = tokio::net::TcpListener::bind(bind_addr)
        .await
        .expect("bind agentx-api");
    axum::serve(listener, agentx_router(AgentXApiService::new()))
        .await
        .expect("serve agentx-api");
}

fn bind_addr_from_env() -> SocketAddr {
    env::var("AGENTX_API_BIND_ADDR")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(|| "127.0.0.1:18086".parse().expect("default bind addr"))
}

fn agentx_router(service: AgentXApiService) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/v1/agentx/templates", get(list_templates))
        .route("/api/v1/agentx/ota/updates", get(agentx_ota_updates))
        .route("/api/v1/agentx/agents", post(create_agent))
        .route("/api/v1/agentx/agents/{agent_id}/bind", post(bind_agent))
        .route(
            "/api/v1/agentx/agents/{agent_id}/test-run",
            post(test_run_agent),
        )
        .route(
            "/api/v1/agentx/runtimes",
            get(list_runtimes).post(register_runtime),
        )
        .route(
            "/api/v1/agentx/runtimes/{runtime_id}/heartbeat",
            post(record_heartbeat),
        )
        .route(
            "/api/v1/agentx/runtimes/{runtime_id}/evidence",
            get(runtime_evidence).post(record_runtime_evidence),
        )
        .route("/api/v1/agentx/runs", post(create_run))
        .route("/api/v1/agentx/runs/{run_id}", get(get_run))
        .with_state(service)
}

async fn health() -> impl IntoResponse {
    Json(serde_json::json!({"status":"ok","service":"agentx-api"}))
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

async fn list_templates(State(service): State<AgentXApiService>) -> impl IntoResponse {
    Json(service.list_templates()).into_response()
}

async fn create_agent(
    State(service): State<AgentXApiService>,
    Json(payload): Json<CreateAgentXAgentRequest>,
) -> impl IntoResponse {
    api_response(service.create_agent(payload), StatusCode::CREATED)
}

async fn bind_agent(
    Path(agent_id): Path<String>,
    State(service): State<AgentXApiService>,
    Json(payload): Json<BindAgentXAgentRequest>,
) -> impl IntoResponse {
    api_response(service.bind_agent(&agent_id, payload), StatusCode::ACCEPTED)
}

async fn test_run_agent(
    Path(agent_id): Path<String>,
    State(service): State<AgentXApiService>,
    Json(payload): Json<TestRunAgentXAgentRequest>,
) -> impl IntoResponse {
    api_response(
        service.test_run_agent(&agent_id, payload),
        StatusCode::ACCEPTED,
    )
}

async fn list_runtimes(State(service): State<AgentXApiService>) -> impl IntoResponse {
    Json(service.list_runtimes()).into_response()
}

async fn register_runtime(
    State(service): State<AgentXApiService>,
    Json(payload): Json<RegisterAgentXRuntimeRequest>,
) -> impl IntoResponse {
    api_response(service.register_runtime(payload), StatusCode::CREATED)
}

async fn record_heartbeat(
    Path(runtime_id): Path<String>,
    State(service): State<AgentXApiService>,
    Json(payload): Json<AgentXRuntimeHeartbeatRequest>,
) -> impl IntoResponse {
    api_response(
        service.record_heartbeat(&runtime_id, payload),
        StatusCode::ACCEPTED,
    )
}

async fn record_runtime_evidence(
    Path(runtime_id): Path<String>,
    State(service): State<AgentXApiService>,
    Json(payload): Json<RecordAgentXEvidenceRequest>,
) -> impl IntoResponse {
    api_response(
        service.record_runtime_evidence(&runtime_id, payload),
        StatusCode::ACCEPTED,
    )
}

async fn runtime_evidence(
    Path(runtime_id): Path<String>,
    State(service): State<AgentXApiService>,
) -> impl IntoResponse {
    api_response(service.runtime_evidence(&runtime_id), StatusCode::OK)
}

async fn create_run(
    State(service): State<AgentXApiService>,
    Json(payload): Json<CreateAgentXRunRequest>,
) -> impl IntoResponse {
    api_response(service.create_run(payload), StatusCode::ACCEPTED)
}

async fn get_run(
    Path(run_id): Path<String>,
    State(service): State<AgentXApiService>,
) -> impl IntoResponse {
    api_response(service.get_run(&run_id), StatusCode::OK)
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

    #[tokio::test]
    async fn agentx_router_exposes_required_backend_closure_routes() {
        let app = agentx_router(AgentXApiService::new());
        for path in [
            "/health",
            "/api/v1/agentx/templates",
            "/api/v1/agentx/ota/updates?product=agentx-runtime&current_build=0",
            "/api/v1/agentx/runtimes",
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
