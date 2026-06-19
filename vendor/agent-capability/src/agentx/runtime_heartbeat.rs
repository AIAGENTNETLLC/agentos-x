//! `agentx.runtime.heartbeat` — 上报运行时心跳到配套服务后端。
//!
//! # Policy
//! 需要 `agentx.runtime.diagnose` 能力。执行委托给 agentx-api。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeHeartbeatInput {
    pub organization_id: String,
    pub runtime_id: String,
    pub runtime_version: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub metrics: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeHeartbeatOutput {
    pub runtime_id: String,
    pub acked_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeHeartbeatPolicy {
    Allowed,
    Denied { reason: String },
}

pub fn evaluate_policy(
    agent_principal_id: &str,
    runtime_id: &str,
) -> RuntimeHeartbeatPolicy {
    if agent_principal_id.is_empty() || runtime_id.is_empty() {
        return RuntimeHeartbeatPolicy::Denied {
            reason: "agent_principal_id and runtime_id are required".to_string(),
        };
    }
    RuntimeHeartbeatPolicy::Allowed
}

pub fn build_receipt(
    agent_principal_id: &str,
    input: &RuntimeHeartbeatInput,
    created_at: chrono::DateTime<chrono::Utc>,
) -> crate::CapabilityExecutionReceipt {
    crate::CapabilityExecutionReceipt::success(
        agent_principal_id,
        "agentx.runtime.heartbeat",
        "agentx-api",
        serde_json::to_value(input).unwrap_or_default(),
        serde_json::json!({ "runtime_id": input.runtime_id, "delegated": true }),
        vec![],
        created_at,
    )
}
