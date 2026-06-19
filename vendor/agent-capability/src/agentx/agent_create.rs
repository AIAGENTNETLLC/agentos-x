//! `agentx.agent.create` — 在组织内创建 AgentX agent 实例。
//!
//! # Policy
//! 需要 `agentx.fleet.deployment.install` 能力。执行委托给 agentx-api。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentCreateInput {
    pub organization_id: String,
    pub template_id: String,
    #[serde(default)]
    pub agent_name: Option<String>,
    #[serde(default)]
    pub config_overrides: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentCreateOutput {
    pub agent_id: String,
    pub organization_id: String,
    pub template_id: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentCreatePolicy {
    Allowed,
    Denied { reason: String },
}

pub fn evaluate_policy(
    agent_principal_id: &str,
    organization_id: &str,
) -> AgentCreatePolicy {
    if agent_principal_id.is_empty() || organization_id.is_empty() {
        return AgentCreatePolicy::Denied {
            reason: "agent_principal_id and organization_id are required".to_string(),
        };
    }
    AgentCreatePolicy::Allowed
}

pub fn build_receipt(
    agent_principal_id: &str,
    input: &AgentCreateInput,
    created_at: chrono::DateTime<chrono::Utc>,
) -> crate::CapabilityExecutionReceipt {
    crate::CapabilityExecutionReceipt::success(
        agent_principal_id,
        "agentx.agent.create",
        "agentx-api",
        serde_json::to_value(input).unwrap_or_default(),
        serde_json::json!({ "organization_id": input.organization_id, "delegated": true }),
        vec![],
        created_at,
    )
}
