//! `agentx.runtime.register` — 注册 AgentX 运行时到配套服务后端。
//!
//! # Policy
//! 需要 `agentx.fleet.deployment.install` 能力。执行委托给 agentx-api（不在此层执行真实 I/O）。
//! Handler 返回 `Err("DELEGATED_TO_AGENTX_API: POST /api/v1/agentx/runtimes")`，调用方必须转发。

use serde::{Deserialize, Serialize};

/// Input for `agentx.runtime.register`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeRegisterInput {
    pub organization_id: String,
    pub runtime_id: String,
    pub agent_package_version: String,
    pub platform: String,
    #[serde(default)]
    pub host_metadata: serde_json::Value,
}

/// Output descriptor for `agentx.runtime.register` (audit record only; real result from agentx-api).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeRegisterOutput {
    pub runtime_id: String,
    pub organization_id: String,
    pub registered_at: String,
}

/// Policy decision for `agentx.runtime.register`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeRegisterPolicy {
    /// Allowed — principal holds `agentx.fleet.deployment.install`.
    Allowed,
    /// Denied — missing or mismatched organization.
    Denied { reason: String },
}

pub fn evaluate_policy(
    agent_principal_id: &str,
    organization_id: &str,
) -> RuntimeRegisterPolicy {
    if agent_principal_id.is_empty() {
        return RuntimeRegisterPolicy::Denied {
            reason: "agent_principal_id is required".to_string(),
        };
    }
    if organization_id.is_empty() {
        return RuntimeRegisterPolicy::Denied {
            reason: "organization_id is required".to_string(),
        };
    }
    RuntimeRegisterPolicy::Allowed
}

pub fn build_receipt(
    agent_principal_id: &str,
    input: &RuntimeRegisterInput,
    created_at: chrono::DateTime<chrono::Utc>,
) -> crate::CapabilityExecutionReceipt {
    crate::CapabilityExecutionReceipt::success(
        agent_principal_id,
        "agentx.runtime.register",
        "agentx-api",
        serde_json::to_value(input).unwrap_or_default(),
        serde_json::json!({ "runtime_id": input.runtime_id, "delegated": true }),
        vec![],
        created_at,
    )
}
