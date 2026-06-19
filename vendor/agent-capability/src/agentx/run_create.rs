//! `agentx.run.create` — 向 agent 提交执行目标，创建 run 记录。
//!
//! # Policy
//! 需要 `agentx.conversation.run` 能力。执行委托给 agentx-api。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunCreateInput {
    pub organization_id: String,
    pub agent_id: String,
    pub goal: String,
    #[serde(default)]
    pub context: serde_json::Value,
    #[serde(default)]
    pub priority: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunCreateOutput {
    pub run_id: String,
    pub agent_id: String,
    pub organization_id: String,
    pub status: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunCreatePolicy {
    Allowed,
    Denied { reason: String },
}

pub fn evaluate_policy(
    agent_principal_id: &str,
    organization_id: &str,
    goal: &str,
) -> RunCreatePolicy {
    if agent_principal_id.is_empty() || organization_id.is_empty() {
        return RunCreatePolicy::Denied {
            reason: "agent_principal_id and organization_id are required".to_string(),
        };
    }
    if goal.is_empty() {
        return RunCreatePolicy::Denied {
            reason: "goal must not be empty".to_string(),
        };
    }
    RunCreatePolicy::Allowed
}

pub fn build_receipt(
    agent_principal_id: &str,
    input: &RunCreateInput,
    created_at: chrono::DateTime<chrono::Utc>,
) -> crate::CapabilityExecutionReceipt {
    crate::CapabilityExecutionReceipt::success(
        agent_principal_id,
        "agentx.run.create",
        "agentx-api",
        serde_json::to_value(input).unwrap_or_default(),
        serde_json::json!({ "agent_id": input.agent_id, "delegated": true }),
        vec![],
        created_at,
    )
}
