//! `agentx.runtime.evidence.record` — 向配套服务记录运行时执行证据。
//!
//! # Policy
//! 需要 `agentx.runtime.config_update` 能力。执行委托给 agentx-api。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeEvidenceRecordInput {
    pub organization_id: String,
    pub runtime_id: String,
    pub evidence_type: String,
    #[serde(default)]
    pub evidence_payload: serde_json::Value,
    #[serde(default)]
    pub run_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeEvidenceRecordOutput {
    pub evidence_id: String,
    pub runtime_id: String,
    pub recorded_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeEvidenceRecordPolicy {
    Allowed,
    Denied { reason: String },
}

pub fn evaluate_policy(
    agent_principal_id: &str,
    runtime_id: &str,
    evidence_type: &str,
) -> RuntimeEvidenceRecordPolicy {
    if agent_principal_id.is_empty() || runtime_id.is_empty() {
        return RuntimeEvidenceRecordPolicy::Denied {
            reason: "agent_principal_id and runtime_id are required".to_string(),
        };
    }
    if evidence_type.is_empty() {
        return RuntimeEvidenceRecordPolicy::Denied {
            reason: "evidence_type must not be empty".to_string(),
        };
    }
    RuntimeEvidenceRecordPolicy::Allowed
}

pub fn build_receipt(
    agent_principal_id: &str,
    input: &RuntimeEvidenceRecordInput,
    created_at: chrono::DateTime<chrono::Utc>,
) -> crate::CapabilityExecutionReceipt {
    crate::CapabilityExecutionReceipt::success(
        agent_principal_id,
        "agentx.runtime.evidence.record",
        "agentx-api",
        serde_json::to_value(input).unwrap_or_default(),
        serde_json::json!({ "runtime_id": input.runtime_id, "evidence_type": input.evidence_type, "delegated": true }),
        vec![],
        created_at,
    )
}
