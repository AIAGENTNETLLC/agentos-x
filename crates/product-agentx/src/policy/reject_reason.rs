use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// AgentX 拒绝执行任务/能力时的标准化原因分类。
///
/// 与 IM 设计宪法 §3a §6.4 直接对接：IM 客户端按此枚举值决定卡片视觉
/// （`blocked` tone fg #DC2626 + `denied` 徽标），用户无需阅读 free-form 错误文本
/// 即可一眼区分"被谁拒绝、为什么"。
///
/// 任何 reject 路径产出的 evidence/receipt 必须携带该枚举的某个 variant；
/// 不要用 `serde_json::Value` 或裸字符串绕过。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RejectReason {
    /// 主体角色不在该能力允许的角色集合内
    /// （例如 Observer 试图执行 Admin 才能跑的 fleet 部署）。
    RoleMismatch,
    /// 主体身份缺失或无法验证
    /// （PrincipalRef 未提供、JWT 验签失败、principal 未在 EOS 注册）。
    AuthorityMissing,
    /// 角色与能力都对，但本地或远程 policy 显式拒绝
    /// （例如该 capability 已被 EOS 控制面下线，或 fleet 在维护窗口）。
    PolicyBlocked,
    /// task_type 不在 runtime 已知 dispatch 表内。
    /// 取代旧的 `execute_unknown_task` 软接受路径。
    UnsupportedTaskType,
    /// session token / install token / refresh token 已过期。
    ExpiredCredential,
    /// 命中高风险策略，需要 IM 用户审批后才能继续。
    /// 与其他 reject 不同：这不是终态，approval 通过后任务会恢复执行。
    RequiresApproval,
    /// EOS 远程鉴权端点不可达（B3 接入后使用）。
    /// fail-closed 默认行为，避免 EOS 下线时 runtime 自治执行。
    RemoteAuthzUnavailable,
}

impl RejectReason {
    /// 是否为终态拒绝（true = 任务终结，false = 可经审批/grant 恢复）。
    pub fn is_terminal(&self) -> bool {
        !matches!(self, Self::RequiresApproval)
    }

    /// IM 客户端用于决定卡片 tone 的简短代码。
    /// `blocked` → 红色（#DC2626），`risk` → 橙色（#EA580C），`grey` → 灰色（仅 unsupported）。
    pub fn im_tone(&self) -> &'static str {
        match self {
            Self::RoleMismatch | Self::AuthorityMissing | Self::PolicyBlocked => "blocked",
            Self::ExpiredCredential | Self::RemoteAuthzUnavailable => "blocked",
            Self::RequiresApproval => "risk",
            Self::UnsupportedTaskType => "grey",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_approval_is_not_terminal() {
        assert!(!RejectReason::RequiresApproval.is_terminal());
        assert!(RejectReason::RoleMismatch.is_terminal());
        assert!(RejectReason::UnsupportedTaskType.is_terminal());
    }

    #[test]
    fn im_tone_mapping_matches_constitution() {
        assert_eq!(RejectReason::RoleMismatch.im_tone(), "blocked");
        assert_eq!(RejectReason::AuthorityMissing.im_tone(), "blocked");
        assert_eq!(RejectReason::PolicyBlocked.im_tone(), "blocked");
        assert_eq!(RejectReason::RequiresApproval.im_tone(), "risk");
        assert_eq!(RejectReason::UnsupportedTaskType.im_tone(), "grey");
    }

    #[test]
    fn serde_uses_snake_case() {
        let json = serde_json::to_string(&RejectReason::RoleMismatch).unwrap();
        assert_eq!(json, "\"role_mismatch\"");
        let parsed: RejectReason = serde_json::from_str("\"authority_missing\"").unwrap();
        assert_eq!(parsed, RejectReason::AuthorityMissing);
    }
}
