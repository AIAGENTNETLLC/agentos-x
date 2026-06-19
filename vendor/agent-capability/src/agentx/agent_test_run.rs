//! `agentx.agent.test_run` — 对 agent 执行测试运行（沙箱验证）。
//!
//! # Policy
//! 需要 `agentx.conversation.run` 能力。执行委托给 agentx-api。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentTestRunInput {
    pub organization_id: String,
    pub agent_id: String,
    #[serde(default)]
    pub test_goal: Option<String>,
    #[serde(default)]
    pub test_context: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentTestRunOutput {
    pub agent_id: String,
    pub run_id: String,
    pub status: String,
    pub started_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentTestRunPolicy {
    Allowed,
    Denied { reason: String },
}

pub fn evaluate_policy(
    agent_principal_id: &str,
    organization_id: &str,
) -> AgentTestRunPolicy {
    if agent_principal_id.is_empty() || organization_id.is_empty() {
        return AgentTestRunPolicy::Denied {
            reason: "agent_principal_id and organization_id are required".to_string(),
        };
    }
    AgentTestRunPolicy::Allowed
}

pub fn build_receipt(
    agent_principal_id: &str,
    input: &AgentTestRunInput,
    created_at: chrono::DateTime<chrono::Utc>,
) -> crate::CapabilityExecutionReceipt {
    crate::CapabilityExecutionReceipt::success(
        agent_principal_id,
        "agentx.agent.test_run",
        "agentx-api",
        serde_json::to_value(input).unwrap_or_default(),
        serde_json::json!({ "agent_id": input.agent_id, "delegated": true }),
        vec![],
        created_at,
    )
}
