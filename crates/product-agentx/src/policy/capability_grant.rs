//! Capability grant 请求（agent 缺权限时主动申请授权）。
//!
//! 对齐 IM 设计宪法 §3a §6.2 + Article II §能力即建议：
//! agent 缺权限时不应静默失败，而要在 IM Today Timeline 渲染"缺权限申请卡"，
//! 用户在卡片内原位 grant，结果绑定到 role 而非单次 agent 实例。
//!
//! 字段对齐：宪法 §3a §6.2 末句"我是 <role>，我请求 <capability>，原因是 …"。
//!
//! 触发点：
//! - `connector_host::execute_capability` `authorize()` 返回 denied
//! - B3 接入 EOS 远程鉴权返回 `RoleMismatch` 时
//! - 任何 `RejectReason::RoleMismatch` 路径

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::registration::AgentRole;

/// 能力授权申请。IM 渲染 grant-request 卡所需的最小字段集。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, JsonSchema, ToSchema)]
pub struct CapabilityGrantRequest {
    /// 提出申请的 agent principal（agin / EOS principal_id，取决于 B3 决议）。
    pub principal: String,
    /// 当前 agent 持有的角色（IM 卡片显示"我是 <role>"）。
    pub role: AgentRole,
    /// 申请的能力 ID（IM 卡片显示"我请求 <capability>"）。
    pub capability: String,
    /// 申请理由（IM 卡片副文案，"原因是 …"）。
    pub reason: String,
    /// 关联 task_id，让 grant 卡可关联到具体执行上下文（IM 用来还原"为什么在这里申请"）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// 目标资源（如有 scope 限制）。B3 与 EOS authz 端点对齐。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_resource: Option<String>,
}

impl CapabilityGrantRequest {
    pub fn new(
        principal: impl Into<String>,
        role: AgentRole,
        capability: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            principal: principal.into(),
            role,
            capability: capability.into(),
            reason: reason.into(),
            task_id: None,
            target_resource: None,
        }
    }

    pub fn with_task_id(mut self, task_id: impl Into<String>) -> Self {
        self.task_id = Some(task_id.into());
        self
    }

    pub fn with_target(mut self, target_resource: impl Into<String>) -> Self {
        self.target_resource = Some(target_resource.into());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grant_request_carries_constitution_required_triple() {
        let req = CapabilityGrantRequest::new(
            "agin-test",
            AgentRole::Observer,
            "shell.exec",
            "user asked agent to restart nginx",
        );
        let json = serde_json::to_value(&req).unwrap();
        // 宪法 §3a §6.2 三字段必填
        assert_eq!(json["role"].as_str(), Some("observer"));
        assert_eq!(json["capability"].as_str(), Some("shell.exec"));
        assert!(json["reason"].as_str().unwrap().contains("nginx"));
        assert_eq!(json["principal"].as_str(), Some("agin-test"));
    }

    #[test]
    fn optional_fields_are_skipped_when_absent() {
        let req =
            CapabilityGrantRequest::new("agin-x", AgentRole::Worker, "cap.a", "because");
        let json = serde_json::to_value(&req).unwrap();
        assert!(json.get("task_id").is_none());
        assert!(json.get("target_resource").is_none());
    }

    #[test]
    fn builder_methods_set_optional_fields() {
        let req = CapabilityGrantRequest::new("a", AgentRole::Admin, "c", "r")
            .with_task_id("task-1")
            .with_target("org:x/fleet:y");
        let json = serde_json::to_value(&req).unwrap();
        assert_eq!(json["task_id"].as_str(), Some("task-1"));
        assert_eq!(json["target_resource"].as_str(), Some("org:x/fleet:y"));
    }

    #[test]
    fn role_serializes_snake_case_for_im() {
        let req = CapabilityGrantRequest::new("a", AgentRole::Delegate, "c", "r");
        let json = serde_json::to_value(&req).unwrap();
        assert_eq!(json["role"].as_str(), Some("delegate"));
    }
}
