//! 审批等待（pending approval）payload。
//!
//! 当 `ControlledCommandPolicy` 命中 `RejectHighRiskRequiresApproval` 时，
//! AgentX 不再终结任务，而是产出本模块的 `ApprovalRequestPayload`，等 IM 用户
//! 在 ApprovalCard 里 Approve 后恢复执行。
//!
//! 对齐 IM 设计宪法 §对话即审批 + Article I `risk` tone 卡片渲染。
//!
//! 字段对齐：
//! - `current_node` / `risk_level` / `rollback_path` 来自 IM 原型 §审批流程展示表格
//! - `expires_at` 让 IM 客户端能渲染倒计时（macOS `ApprovalPayload` 待补此字段，B4 IM 侧改）
//! - `approval_ref` 是 AgentX 等审批结果时轮询的 ID（对应 IM `ApprovalGate.id`）
//!
//! B4 阶段会在 `RejectReason::RequiresApproval` 路径调用 IM
//! `POST /api/v1/im/conversations/{id}/approval-card` 端点（已实现，
//! `IM产品/apps/im-api/src/routes.rs:4713`）；本模块只负责 payload 形状。

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::contracts::im_receipt::ImRiskSeverity;

/// 审批等待 payload。IM 渲染 ApprovalCard 所需的最小字段集。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, JsonSchema, ToSchema)]
pub struct ApprovalRequestPayload {
    /// AgentX 任务/命令的稳定 ID（IM 用来关联回执）。
    pub task_id: String,
    /// 命中的 capability / command type（如 `shell.exec`）。
    pub capability_id: String,
    /// 当前流程节点（IM 用作卡片标题，对齐宪法 §审批流程展示 `current_node` 列）。
    pub current_node: String,
    /// IM 卡片视觉风险分级。
    pub risk_level: ImRiskSeverity,
    /// 拒绝/回滚路径描述（如 `agent.rollback.shell_exec` 或自由文本）。
    pub rollback_path: String,
    /// 审批截止时间。IM 客户端用作倒计时；超时后 EOS 自动 expire ApprovalGate。
    pub expires_at: DateTime<Utc>,
    /// 已创建的 ApprovalGate ID（AgentX 等结果时轮询用）。
    /// 在 IM 端点尚未调用前为 None；调用后填充。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_ref: Option<String>,
    /// 自由文本理由（IM 卡片副文案，可选）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ApprovalRequestPayload {
    /// 构造一个最小合法的审批请求（approval_ref 留空，由 IM 调用回填）。
    pub fn new(
        task_id: impl Into<String>,
        capability_id: impl Into<String>,
        current_node: impl Into<String>,
        risk_level: ImRiskSeverity,
        rollback_path: impl Into<String>,
        ttl_seconds: i64,
    ) -> Self {
        Self {
            task_id: task_id.into(),
            capability_id: capability_id.into(),
            current_node: current_node.into(),
            risk_level,
            rollback_path: rollback_path.into(),
            expires_at: Utc::now() + chrono::Duration::seconds(ttl_seconds),
            approval_ref: None,
            reason: None,
        }
    }

    /// 检查 payload 是否已过期（轮询时跳出循环）。
    pub fn is_expired(&self) -> bool {
        Utc::now() >= self.expires_at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_includes_six_im_constitution_fields() {
        let payload = ApprovalRequestPayload::new(
            "task-001",
            "shell.exec",
            "agent.dispatch.shell_exec",
            ImRiskSeverity::L3,
            "agent.rollback.shell_exec",
            300,
        );
        let json = serde_json::to_value(&payload).unwrap();
        // IM 宪法 §审批流程展示 + Article I 必填字段
        assert!(json.get("task_id").is_some());
        assert!(json.get("capability_id").is_some());
        assert!(json.get("current_node").is_some());
        assert!(json.get("risk_level").is_some());
        assert!(json.get("rollback_path").is_some());
        assert!(json.get("expires_at").is_some());
        // approval_ref 未设定时不应序列化为 null
        assert!(json.get("approval_ref").is_none());
    }

    #[test]
    fn risk_level_serializes_as_snake_case() {
        let payload = ApprovalRequestPayload::new(
            "t",
            "c",
            "n",
            ImRiskSeverity::L4,
            "r",
            60,
        );
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(json["risk_level"].as_str(), Some("l4"));
    }

    #[test]
    fn expires_at_drives_is_expired() {
        let mut payload = ApprovalRequestPayload::new(
            "t",
            "c",
            "n",
            ImRiskSeverity::L2,
            "r",
            300,
        );
        assert!(!payload.is_expired());
        payload.expires_at = Utc::now() - chrono::Duration::seconds(10);
        assert!(payload.is_expired());
    }

    #[test]
    fn approval_ref_roundtrip() {
        let mut payload = ApprovalRequestPayload::new(
            "t",
            "c",
            "n",
            ImRiskSeverity::L1,
            "r",
            60,
        );
        payload.approval_ref = Some("appr-abc".to_string());
        let json = serde_json::to_string(&payload).unwrap();
        let parsed: ApprovalRequestPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.approval_ref.as_deref(), Some("appr-abc"));
    }
}
