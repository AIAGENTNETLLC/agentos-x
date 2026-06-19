//! 审批领域类型 + 状态机合法性校验（纯类型 + 纯函数·无 DB 依赖）。
//!
//! 重塑自 EOS `kernel-contracts` 的 `ApprovalStatus` / `ApprovalStepStatus` /
//! `ApprovalSummary` / `ApprovalStepSummary` / `ApprovalTemplateStep` 等，删多租户字段、
//! 在步骤级补 [`SignMode`]（顺签 / 会签 / 或签）。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// principal 引用（人 / agent 对等·`person:<uuid>` / `agent:<uuid>`）。
///
/// 重塑自 EOS `PrincipalRef`（`principal_id` + `principal_type`）。AgentOS X 单租户下
/// 审批只认 principal_ref、不查组织成员表（成员校验是 HR crate 的边界）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PrincipalRef {
    /// principal 唯一 id（uuid 或业务 id）。
    pub principal_id: String,
    /// principal 类型（`person` / `agent`）。
    pub principal_type: String,
}

impl PrincipalRef {
    /// 构造一个 principal 引用。
    pub fn new(principal_id: impl Into<String>, principal_type: impl Into<String>) -> Self {
        Self {
            principal_id: principal_id.into(),
            principal_type: principal_type.into(),
        }
    }

    /// 便捷构造一个人类 principal。
    pub fn person(principal_id: impl Into<String>) -> Self {
        Self::new(principal_id, "person")
    }

    /// 便捷构造一个 agent principal。
    pub fn agent(principal_id: impl Into<String>) -> Self {
        Self::new(principal_id, "agent")
    }

    /// 两个 principal 是否同一（id + type 全等）。
    pub fn matches(&self, other: &PrincipalRef) -> bool {
        self.principal_id == other.principal_id && self.principal_type == other.principal_type
    }
}

/// 单步审批模式（EOS 未在步骤建模·本 crate 单租户增强重塑）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignMode {
    /// 顺签：单审批人（或多审批人逐个串行·本 crate 一步一审批人时即顺签）。
    Sequential,
    /// 会签：本步多审批人**全部通过**才推进，任一拒绝即整单拒绝。
    All,
    /// 或签：本步多审批人**任一通过**即推进，全部拒绝才整单拒绝。
    Any,
}

impl SignMode {
    /// 稳定字符串（落库值）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Sequential => "sequential",
            Self::All => "all",
            Self::Any => "any",
        }
    }

    /// 从落库字符串解析。
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "sequential" => Ok(Self::Sequential),
            "all" => Ok(Self::All),
            "any" => Ok(Self::Any),
            other => Err(ModelError::InvalidSignMode(other.to_string())),
        }
    }
}

/// 审批实例总状态机。
///
/// 重塑自 EOS `ApprovalStatus`（pending/approved/rejected/withdrawn）。
/// - `pending`：流转中（某步待决）。
/// - `approved`：全部步骤通过（终态）。
/// - `rejected`：任一步骤拒绝（终态）。
/// - `withdrawn`：发起人撤回（终态）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Rejected,
    Withdrawn,
}

impl ApprovalStatus {
    /// 稳定字符串（落库值）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Withdrawn => "withdrawn",
        }
    }

    /// 从落库字符串解析。
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "pending" => Ok(Self::Pending),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            "withdrawn" => Ok(Self::Withdrawn),
            other => Err(ModelError::InvalidStatus(other.to_string())),
        }
    }

    /// 是否终态（不可再流转）。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Approved | Self::Rejected | Self::Withdrawn)
    }

    /// 校验实例状态流转是否合法（拦非法跳变）。
    ///
    /// 合法：pending→approved / pending→rejected / pending→withdrawn。
    /// 终态不可再转（EOS 各 handler 都先校 `status == Pending` 才动·此处把该不变式固化为函数）。
    pub fn can_transition_to(&self, to: ApprovalStatus) -> bool {
        use ApprovalStatus::*;
        matches!(
            (self, to),
            (Pending, Approved) | (Pending, Rejected) | (Pending, Withdrawn)
        )
    }
}

/// 审批步骤状态机。
///
/// 重塑自 EOS `ApprovalStepStatus`（pending/waiting/approved/rejected/cancelled）。
/// - `waiting`：未轮到（前序步未结·EOS 0013 引入 waiting 态区分"未轮到"与"被取消"）。
/// - `pending`：当前步待决。
/// - `approved` / `rejected`：已决（终态）。
/// - `cancelled`：被撤回 / 整单终止时取消（终态）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStepStatus {
    Waiting,
    Pending,
    Approved,
    Rejected,
    Cancelled,
}

impl ApprovalStepStatus {
    /// 稳定字符串（落库值）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Cancelled => "cancelled",
        }
    }

    /// 从落库字符串解析。
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "waiting" => Ok(Self::Waiting),
            "pending" => Ok(Self::Pending),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(ModelError::InvalidStepStatus(other.to_string())),
        }
    }

    /// 是否终态（步骤不可再被本人决策）。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Approved | Self::Rejected | Self::Cancelled)
    }

    /// 校验步骤状态流转是否合法。
    ///
    /// 合法：waiting→pending（轮到）/ waiting→cancelled（整单撤回）/
    /// pending→approved / pending→rejected / pending→cancelled（撤回当前步）。
    pub fn can_transition_to(&self, to: ApprovalStepStatus) -> bool {
        use ApprovalStepStatus::*;
        matches!(
            (self, to),
            (Waiting, Pending)
                | (Waiting, Cancelled)
                | (Pending, Approved)
                | (Pending, Rejected)
                | (Pending, Cancelled)
        )
    }
}

/// 审批模板状态（重塑自 EOS `ApprovalTemplateStatus`·migration 0012）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalTemplateStatus {
    Active,
    Archived,
}

impl ApprovalTemplateStatus {
    /// 稳定字符串（落库值）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archived => "archived",
        }
    }

    /// 从落库字符串解析。
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "active" => Ok(Self::Active),
            "archived" => Ok(Self::Archived),
            other => Err(ModelError::InvalidTemplateStatus(other.to_string())),
        }
    }
}

/// 模板单步规格（重塑自 EOS `ApprovalTemplateStep`·补 `sign_mode` + 多审批人）。
///
/// EOS 一步一审批人；本 crate 一步可挂多审批人 + [`SignMode`]，支持会签 / 或签。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateStepSpec {
    /// 步序（0 起·与 EOS step_index 一致）。
    pub step_index: usize,
    /// 本步审批人（顺签时长度 1·会签 / 或签时可多人）。
    pub approvers: Vec<PrincipalRef>,
    /// 本步审批模式。
    pub sign_mode: SignMode,
}

impl TemplateStepSpec {
    /// 顺签单审批人步（最常见·对齐 EOS 单审批人链）。
    pub fn sequential(step_index: usize, approver: PrincipalRef) -> Self {
        Self {
            step_index,
            approvers: vec![approver],
            sign_mode: SignMode::Sequential,
        }
    }

    /// 会签步（全部通过才推进）。
    pub fn all(step_index: usize, approvers: Vec<PrincipalRef>) -> Self {
        Self {
            step_index,
            approvers,
            sign_mode: SignMode::All,
        }
    }

    /// 或签步（任一通过即推进）。
    pub fn any(step_index: usize, approvers: Vec<PrincipalRef>) -> Self {
        Self {
            step_index,
            approvers,
            sign_mode: SignMode::Any,
        }
    }
}

/// 审批模板（重塑自 EOS `ApprovalTemplateSummary`·删 org 字段·保留版本号语义）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalTemplate {
    pub template_id: String,
    /// 组织号（实例级常量·来自 InstanceContext）。
    pub organization_id: String,
    /// 业务键（同实例内唯一·如 `expense_claim`）。
    pub template_key: String,
    /// 版本号（更新模板时递增·已发起实例引用快照不受影响·EOS 0014/0015 语义）。
    pub template_version: i32,
    pub name: String,
    pub status: ApprovalTemplateStatus,
    /// 步骤规格（按 step_index 升序）。
    pub steps: Vec<TemplateStepSpec>,
    /// 表单 schema（可选·发起时随模板快照固化进实例）。
    pub form_schema: Option<serde_json::Value>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub archived_at: Option<DateTime<Utc>>,
}

/// 审批实例（重塑自 EOS `ApprovalSummary`·删 org WHERE 外壳·保留模板快照语义）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalInstance {
    pub approval_id: String,
    pub organization_id: String,
    pub title: String,
    /// 引用的模板（发起时固化·EOS template_snapshot 语义·模板事后改版不影响在途实例）。
    pub template_id: String,
    pub template_key: String,
    pub template_version: i32,
    pub status: ApprovalStatus,
    /// 发起人。
    pub applicant: PrincipalRef,
    /// 当前步序（0 起）。
    pub current_step_index: usize,
    /// 步骤总数（快照·便于 UI 展示 [当前/总数]）。
    pub total_steps: usize,
    /// 表单数据。
    pub form_data: serde_json::Value,
    /// 模板快照（发起时固化·JSON·含步骤规格）。
    pub template_snapshot: serde_json::Value,
    pub form_schema_snapshot: Option<serde_json::Value>,
    /// 最终决策意见（终态时写）。
    pub decision_comment: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
}

/// 审批步骤实例（重塑自 EOS `ApprovalStepSummary`·补 sign_mode + 单审批人决策行）。
///
/// 会签 / 或签步会展开成同 `step_index` 下的多行（每审批人一行），靠 `sign_mode` +
/// 同 step_index 的兄弟行聚合判定推进（见 [`crate::engine`]）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalStep {
    pub step_id: String,
    pub approval_id: String,
    pub organization_id: String,
    pub step_index: usize,
    pub sign_mode: SignMode,
    /// 本行审批人。
    pub approver: PrincipalRef,
    pub status: ApprovalStepStatus,
    pub comment: Option<String>,
    pub acted_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// 审批评论（重塑自 EOS `ApprovalCommentSummary`·migration 0048·删 org 外壳）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalComment {
    pub comment_id: String,
    pub approval_id: String,
    pub organization_id: String,
    pub body: String,
    /// 关联证据 id 列表（指向 approval_evidence）。
    pub evidence_refs: Vec<String>,
    pub author: PrincipalRef,
    pub created_at: DateTime<Utc>,
}

/// 审批证据（重塑自 EOS `ApprovalEvidenceSummary`·migration 0048·删 org 外壳·带 checksum）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalEvidence {
    pub evidence_id: String,
    pub approval_id: String,
    pub organization_id: String,
    /// 证据类型（`file` / `link` / `screenshot` …·自由字符串）。
    pub evidence_type: String,
    pub title: String,
    pub uri: String,
    pub checksum: Option<String>,
    pub metadata: serde_json::Value,
    pub submitted_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
}

/// 领域类型错误。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ModelError {
    #[error("invalid sign mode: {0}")]
    InvalidSignMode(String),
    #[error("invalid approval status: {0}")]
    InvalidStatus(String),
    #[error("invalid approval step status: {0}")]
    InvalidStepStatus(String),
    #[error("invalid template status: {0}")]
    InvalidTemplateStatus(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_mode_roundtrip() {
        for m in [SignMode::Sequential, SignMode::All, SignMode::Any] {
            assert_eq!(SignMode::parse(m.as_str()).unwrap(), m);
        }
        assert!(SignMode::parse("bogus").is_err());
    }

    #[test]
    fn approval_status_roundtrip_and_terminal() {
        for s in [
            ApprovalStatus::Pending,
            ApprovalStatus::Approved,
            ApprovalStatus::Rejected,
            ApprovalStatus::Withdrawn,
        ] {
            assert_eq!(ApprovalStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(ApprovalStatus::parse("nope").is_err());
        assert!(!ApprovalStatus::Pending.is_terminal());
        assert!(ApprovalStatus::Approved.is_terminal());
        assert!(ApprovalStatus::Rejected.is_terminal());
        assert!(ApprovalStatus::Withdrawn.is_terminal());
    }

    #[test]
    fn approval_status_transition_legal_and_illegal() {
        use ApprovalStatus::*;
        // 合法
        assert!(Pending.can_transition_to(Approved));
        assert!(Pending.can_transition_to(Rejected));
        assert!(Pending.can_transition_to(Withdrawn));
        // 非法：终态再转 / 倒退 / 终态间跳变
        assert!(!Approved.can_transition_to(Pending));
        assert!(!Approved.can_transition_to(Rejected));
        assert!(!Rejected.can_transition_to(Approved));
        assert!(!Withdrawn.can_transition_to(Approved));
        assert!(!Pending.can_transition_to(Pending));
    }

    #[test]
    fn step_status_roundtrip_and_transition() {
        for s in [
            ApprovalStepStatus::Waiting,
            ApprovalStepStatus::Pending,
            ApprovalStepStatus::Approved,
            ApprovalStepStatus::Rejected,
            ApprovalStepStatus::Cancelled,
        ] {
            assert_eq!(ApprovalStepStatus::parse(s.as_str()).unwrap(), s);
        }
        use ApprovalStepStatus::*;
        // 合法
        assert!(Waiting.can_transition_to(Pending));
        assert!(Waiting.can_transition_to(Cancelled));
        assert!(Pending.can_transition_to(Approved));
        assert!(Pending.can_transition_to(Rejected));
        assert!(Pending.can_transition_to(Cancelled));
        // 非法
        assert!(!Waiting.can_transition_to(Approved));
        assert!(!Approved.can_transition_to(Pending));
        assert!(!Cancelled.can_transition_to(Pending));
        assert!(Approved.is_terminal());
        assert!(!Waiting.is_terminal());
    }

    #[test]
    fn template_status_roundtrip() {
        assert_eq!(
            ApprovalTemplateStatus::parse("active").unwrap(),
            ApprovalTemplateStatus::Active
        );
        assert_eq!(
            ApprovalTemplateStatus::parse("archived").unwrap(),
            ApprovalTemplateStatus::Archived
        );
        assert!(ApprovalTemplateStatus::parse("x").is_err());
    }

    #[test]
    fn principal_matches() {
        let a = PrincipalRef::person("u1");
        let b = PrincipalRef::person("u1");
        let c = PrincipalRef::agent("u1");
        assert!(a.matches(&b));
        assert!(!a.matches(&c)); // 同 id 不同 type 不算同一
    }
}
