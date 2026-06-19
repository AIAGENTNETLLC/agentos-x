//! `agentx.agent.bind` — 将 agent 绑定到指定运行时。
//!
//! # Policy
//! 需要 `agentx.fleet.deployment.install` 能力。执行委托给 agentx-api。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentBindInput {
    pub organization_id: String,
    pub agent_id: String,
    pub runtime_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentBindOutput {
    pub agent_id: String,
    pub runtime_id: String,
    pub bound_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentBindPolicy {
    Allowed,
    Denied { reason: String },
}

pub fn evaluate_policy(
    agent_principal_id: &str,
    organization_id: &str,
) -> AgentBindPolicy {
    if agent_principal_id.is_empty() || organization_id.is_empty() {
        return AgentBindPolicy::Denied {
            reason: "agent_principal_id and organization_id are required".to_string(),
        };
    }
    AgentBindPolicy::Allowed
}

pub fn build_receipt(
    agent_principal_id: &str,
    input: &AgentBindInput,
    created_at: chrono::DateTime<chrono::Utc>,
) -> crate::CapabilityExecutionReceipt {
    crate::CapabilityExecutionReceipt::success(
        agent_principal_id,
        "agentx.agent.bind",
        "agentx-api",
        serde_json::to_value(input).unwrap_or_default(),
        serde_json::json!({ "agent_id": input.agent_id, "runtime_id": input.runtime_id, "delegated": true }),
        vec![],
        created_at,
    )
}
