//! IM `ExecutionReceipt` / `ApprovalGate` / 相关状态枚举的**只读镜像**。
//!
//! 镜像源：`IM产品/services/im-service/src/domain.rs`
//!
//! 字段、枚举 variant、serde rename 规则必须与 IM 端 byte-for-byte 一致。
//! 任何改动必须 cross-check IM 端最新定义。

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// 镜像 `IM::ExecutionReceipt`（im-service domain.rs:1207）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, JsonSchema, ToSchema)]
pub struct ImExecutionReceipt {
    pub id: String,
    pub run_id: String,
    pub receipt_type: ImReceiptType,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_refs: Option<serde_json::Value>,
    pub requires_action: bool,
    pub created_at: DateTime<Utc>,
}

/// 镜像 `IM::ReceiptType`（im-service domain.rs:346）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImReceiptType {
    Progress,
    Output,
    Risk,
    RequestInput,
    RequestApproval,
    Final,
}

/// 镜像 `IM::RiskSeverity`（im-service domain.rs:357）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImRiskSeverity {
    L1,
    L2,
    L3,
    L4,
}

/// 镜像 `IM::ApprovalGate`（im-service domain.rs:1257）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, JsonSchema, ToSchema)]
pub struct ImApprovalGate {
    pub id: String,
    pub delegation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_principal_id: Option<String>,
    pub status: ImApprovalGateStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<DateTime<Utc>>,
}

/// 镜像 `IM::ApprovalGateStatus`（im-service domain.rs:283）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImApprovalGateStatus {
    Pending,
    Approved,
    Rejected,
    Expired,
}

impl ImApprovalGateStatus {
    /// 终态判断：B4 审批等待循环遇到终态即停止轮询。
    pub fn is_terminal(&self) -> bool {
        !matches!(self, Self::Pending)
    }
}

/// 镜像 `IM::ExecutionRunStatus`（im-service domain.rs:243）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImExecutionRunStatus {
    Queued,
    Running,
    WaitingInput,
    WaitingApproval,
    Succeeded,
    Failed,
    Interrupted,
    RolledBack,
}

/// IM 设计宪法 §Receipt Contract 要求的 6 字段最小集。
///
/// AgentX runtime 在 `ack_task` 上报前，必须保证 `result` JSON 含有这 6 个字段
/// （缺失字段以"中性默认值"填充），IM 客户端才能正确渲染 ReceiptCard。
///
/// 字段语义对齐：
/// - `reply_text`：人类可读的执行结果文本（IM 卡片主文案）
/// - `tool_calls`：本次执行调用过的工具/能力列表（结构化，IM 用来生成 capability chips）
/// - `risk`：风险等级（对应 `ImRiskSeverity`，决定 IM 卡片 tone）
/// - `approval_required`：是否需要审批介入（true 时 IM 用 risk tone + 审批按钮）
/// - `evidence_refs`：相关 evidence ID 列表（IM 右键卡片 → "看这件事怎么发生的"）
/// - `next_actions`：建议的下一步动作（IM 卡片底部 chip）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, JsonSchema, ToSchema)]
pub struct ImReceiptResultEnvelope {
    #[serde(default)]
    pub reply_text: String,
    #[serde(default)]
    pub tool_calls: Vec<serde_json::Value>,
    #[serde(default = "default_risk_level")]
    pub risk: String,
    #[serde(default)]
    pub approval_required: bool,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
    #[serde(default)]
    pub next_actions: Vec<String>,
    /// 其余产品自定义字段保留在 `extra` 中，不影响 IM 渲染。
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

fn default_risk_level() -> String {
    "low".to_string()
}

impl ImReceiptResultEnvelope {
    /// 用一个 reply 文本构造最小合法 receipt（其余字段走默认）。
    pub fn from_reply_text(reply_text: impl Into<String>) -> Self {
        Self {
            reply_text: reply_text.into(),
            tool_calls: vec![],
            risk: default_risk_level(),
            approval_required: false,
            evidence_refs: vec![],
            next_actions: vec![],
            extra: serde_json::Map::new(),
        }
    }
}

/// 把任意 `serde_json::Value` 形塑成 IM Receipt 6 字段最小集。
///
/// 用法：在 `ack_task` 前对 `result` 调一次，确保发到 IM 的 receipt 不丢字段。
/// 现有字段（如 conversation 已经生成的完整 6 字段）原样保留；缺失字段以默认值补齐。
pub fn ensure_im_receipt_shape(value: &mut serde_json::Value) {
    if !value.is_object() {
        // 非对象类型（null/数组/字符串）→ 包装成 envelope.reply_text
        let reply = value.as_str().map(|s| s.to_string()).unwrap_or_default();
        let envelope = ImReceiptResultEnvelope::from_reply_text(reply);
        *value = serde_json::to_value(envelope).expect("envelope serializes");
        return;
    }
    let map = value.as_object_mut().expect("verified object above");
    if !map.contains_key("reply_text") {
        let inferred = map
            .get("reply")
            .or_else(|| map.get("message"))
            .or_else(|| map.get("text"))
            .or_else(|| map.get("result"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_default();
        map.insert(
            "reply_text".to_string(),
            serde_json::Value::String(inferred),
        );
    }
    if !map.contains_key("tool_calls") {
        map.insert("tool_calls".to_string(), serde_json::Value::Array(vec![]));
    }
    if !map.contains_key("risk") {
        // 已有 risk_level 时优先沿用 IM 旧字段名
        let risk = map
            .get("risk_level")
            .and_then(|v| v.as_str())
            .unwrap_or("low")
            .to_string();
        map.insert("risk".to_string(), serde_json::Value::String(risk));
    }
    if !map.contains_key("approval_required") {
        map.insert(
            "approval_required".to_string(),
            serde_json::Value::Bool(false),
        );
    }
    if !map.contains_key("evidence_refs") {
        map.insert(
            "evidence_refs".to_string(),
            serde_json::Value::Array(vec![]),
        );
    }
    if !map.contains_key("next_actions") {
        map.insert(
            "next_actions".to_string(),
            serde_json::Value::Array(vec![]),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipt_type_serde_matches_im_snake_case() {
        assert_eq!(
            serde_json::to_string(&ImReceiptType::RequestApproval).unwrap(),
            "\"request_approval\"",
        );
        let parsed: ImReceiptType = serde_json::from_str("\"final\"").unwrap();
        assert_eq!(parsed, ImReceiptType::Final);
    }

    #[test]
    fn risk_severity_serde_lowercase_levels() {
        assert_eq!(
            serde_json::to_string(&ImRiskSeverity::L3).unwrap(),
            "\"l3\"",
        );
    }

    #[test]
    fn approval_gate_status_terminal_detection() {
        assert!(!ImApprovalGateStatus::Pending.is_terminal());
        assert!(ImApprovalGateStatus::Approved.is_terminal());
        assert!(ImApprovalGateStatus::Rejected.is_terminal());
        assert!(ImApprovalGateStatus::Expired.is_terminal());
    }

    #[test]
    fn execution_receipt_roundtrip_with_im_shape() {
        let raw = r#"{
            "id": "rcpt-001",
            "run_id": "run-001",
            "receipt_type": "final",
            "summary": "task complete",
            "artifact_refs": {"evidence_refs": ["evd-1"]},
            "requires_action": false,
            "created_at": "2026-05-24T01:23:45Z"
        }"#;
        let parsed: ImExecutionReceipt = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.id, "rcpt-001");
        assert_eq!(parsed.receipt_type, ImReceiptType::Final);
        assert!(!parsed.requires_action);
        // Re-serialize → deserialize idempotence
        let back = serde_json::to_string(&parsed).unwrap();
        let again: ImExecutionReceipt = serde_json::from_str(&back).unwrap();
        assert_eq!(again, parsed);
    }

    #[test]
    fn ensure_shape_fills_missing_fields_with_defaults() {
        let mut v = serde_json::json!({"task_id": "t1", "diagnostic": {"ok": true}});
        ensure_im_receipt_shape(&mut v);
        let obj = v.as_object().unwrap();
        assert_eq!(obj.get("reply_text").unwrap().as_str(), Some(""));
        assert_eq!(obj.get("risk").unwrap().as_str(), Some("low"));
        assert_eq!(obj.get("approval_required").unwrap().as_bool(), Some(false));
        assert!(obj.get("tool_calls").unwrap().as_array().unwrap().is_empty());
        assert!(obj
            .get("evidence_refs")
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty());
        assert!(obj
            .get("next_actions")
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty());
        // 原有字段保留
        assert_eq!(obj.get("task_id").unwrap().as_str(), Some("t1"));
    }

    #[test]
    fn ensure_shape_preserves_existing_six_fields() {
        let mut v = serde_json::json!({
            "reply_text": "done",
            "tool_calls": [{"name": "x"}],
            "risk": "high",
            "approval_required": true,
            "evidence_refs": ["evd-1"],
            "next_actions": ["retry"]
        });
        let before = v.clone();
        ensure_im_receipt_shape(&mut v);
        assert_eq!(v, before, "已有 6 字段不应被覆盖");
    }

    #[test]
    fn ensure_shape_migrates_risk_level_alias() {
        let mut v = serde_json::json!({"risk_level": "critical"});
        ensure_im_receipt_shape(&mut v);
        assert_eq!(v["risk"].as_str(), Some("critical"));
    }

    #[test]
    fn ensure_shape_wraps_non_object_into_envelope() {
        let mut v = serde_json::json!("plain text result");
        ensure_im_receipt_shape(&mut v);
        assert!(v.is_object());
        assert_eq!(v["reply_text"].as_str(), Some("plain text result"));
        assert_eq!(v["risk"].as_str(), Some("low"));
    }

    #[test]
    fn envelope_roundtrip_preserves_extra_fields() {
        let raw = r#"{
            "reply_text": "ok",
            "tool_calls": [],
            "risk": "low",
            "approval_required": false,
            "evidence_refs": [],
            "next_actions": [],
            "custom_field": "preserved"
        }"#;
        let parsed: ImReceiptResultEnvelope = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.extra.get("custom_field").unwrap().as_str(), Some("preserved"));
        let back = serde_json::to_value(&parsed).unwrap();
        assert_eq!(back["custom_field"].as_str(), Some("preserved"));
    }

    #[test]
    fn approval_gate_with_expires_at_deserializes() {
        let raw = r#"{
            "id": "appr-1",
            "delegation_id": "dlg-1",
            "status": "pending",
            "expires_at": "2026-05-25T00:00:00Z",
            "created_at": "2026-05-24T00:00:00Z"
        }"#;
        let parsed: ImApprovalGate = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.status, ImApprovalGateStatus::Pending);
        assert!(parsed.expires_at.is_some());
        assert!(parsed.reviewer_principal_id.is_none());
    }
}
