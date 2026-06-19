//! 表单 / 低代码领域类型 + 字段校验规则纯逻辑（无 DB 依赖·可单测）。
//!
//! 重塑自 EOS `enterprise_form_templates` / `enterprise_form_field_library` /
//! `enterprise_form_submissions` / `enterprise_form_fill_links` /
//! `enterprise_low_code_data_models` / `enterprise_low_code_automation_rules` /
//! `enterprise_low_code_automation_runs`（migration 0026/0051-0053/0064/0066）。
//!
//! # 重塑取舍（诚实标注·EOS 源全新未生产验证·高风险）
//! - **EOS 现状**：表单字段只以 JSONB `fields` 存模板、`form_data` 存提交，**完全不做服务端校验**；
//!   字段库只存 `control_type` + `field` JSON；低代码只有数据模型 / 页面 / 自动化规则**表壳**，
//!   无校验引擎、无触发匹配、无动作执行。
//! - **本 crate 增强重塑（真做）**：把字段定义结构化为 [`FieldDef`] + [`ControlType`] + [`FieldRules`]，
//!   建**真校验引擎** [`validate_submission`]（必填 / 类型 / 长度 / 数值范围 / 正则 / 选项枚举），
//!   建**真触发匹配** [`AutomationTrigger::matches`]（事件类型 + 简单字段条件）。
//! - **刻意标桩（不贪大）**：低代码只做"数据模型 schema + 数据记录 CRUD + 视图 JSON 存储"，
//!   **不做**可视化页面编排运行时 / 页面渲染 / 复杂查询 DSL；自动化只做"触发匹配 + 动作描述落库 +
//!   run 生命周期状态机骨架"，**动作真正执行（发邮件 / 调审批 / 写记录）留桩**（[`AutomationAction`]
//!   只描述意图·`execute` 不在本 crate）。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// principal 引用（人 / agent 对等·与 office-approval 同形）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PrincipalRef {
    pub principal_id: String,
    pub principal_type: String,
}

impl PrincipalRef {
    pub fn new(principal_id: impl Into<String>, principal_type: impl Into<String>) -> Self {
        Self {
            principal_id: principal_id.into(),
            principal_type: principal_type.into(),
        }
    }
    pub fn person(principal_id: impl Into<String>) -> Self {
        Self::new(principal_id, "person")
    }
    pub fn agent(principal_id: impl Into<String>) -> Self {
        Self::new(principal_id, "agent")
    }
}

/// 字段控件类型（重塑自 EOS `control_type` 自由字符串·此处枚举化收敛）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlType {
    /// 单行文本。
    Text,
    /// 多行文本。
    Textarea,
    /// 数值（整数 / 小数）。
    Number,
    /// 布尔（勾选）。
    Boolean,
    /// 日期（ISO8601 字符串）。
    Date,
    /// 单选（值必须在 options 内）。
    Select,
    /// 多选（值是数组·每项必须在 options 内）。
    MultiSelect,
}

impl ControlType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Textarea => "textarea",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Date => "date",
            Self::Select => "select",
            Self::MultiSelect => "multi_select",
        }
    }
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "text" => Ok(Self::Text),
            "textarea" => Ok(Self::Textarea),
            "number" => Ok(Self::Number),
            "boolean" => Ok(Self::Boolean),
            "date" => Ok(Self::Date),
            "select" => Ok(Self::Select),
            "multi_select" => Ok(Self::MultiSelect),
            other => Err(ModelError::InvalidControlType(other.to_string())),
        }
    }
}

/// 字段校验规则（增强重塑·EOS 无此结构·全部可选·缺省即不校验该维度）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FieldRules {
    /// 是否必填。
    #[serde(default)]
    pub required: bool,
    /// 文本最小长度（字符数）。
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub min_len: Option<usize>,
    /// 文本最大长度（字符数）。
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub max_len: Option<usize>,
    /// 数值最小值（含）。
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub min: Option<f64>,
    /// 数值最大值（含）。
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub max: Option<f64>,
    /// 正则模式（文本·本 crate 用轻量子集匹配·见 [`crate::engine::regex_lite_matches`]）。
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub pattern: Option<String>,
    /// 选项集（select / multi_select 的合法值·非空则取值必在其中）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
}

/// 单个字段定义（重塑自 EOS 字段库 row + 模板 fields JSON 项·结构化）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldDef {
    /// 字段键（form_data 里的 key·模板内唯一）。
    pub field_key: String,
    /// 展示标签。
    pub label: String,
    pub control_type: ControlType,
    #[serde(default)]
    pub rules: FieldRules,
}

impl FieldDef {
    /// 便捷构造一个文本字段。
    pub fn text(field_key: impl Into<String>, label: impl Into<String>, required: bool) -> Self {
        Self {
            field_key: field_key.into(),
            label: label.into(),
            control_type: ControlType::Text,
            rules: FieldRules {
                required,
                ..Default::default()
            },
        }
    }
}

/// 字段库条目（重塑自 EOS `enterprise_form_field_library`·可复用字段定义）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldLibraryEntry {
    pub entry_id: String,
    pub organization_id: String,
    /// 库内唯一键（EOS UNIQUE(org, field_key)）。
    pub field_key: String,
    pub field: FieldDef,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 表单模板（重塑自 EOS `enterprise_form_templates`·fields 结构化为 Vec<FieldDef>）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormTemplate {
    pub template_id: String,
    pub organization_id: String,
    pub name: String,
    pub fields: Vec<FieldDef>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 表单提交状态（重塑自 EOS `enterprise_form_submissions.status`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionStatus {
    /// 已提交（待处理）。
    Submitted,
    /// 已处理 / 已归档。
    Processed,
    /// 作废。
    Voided,
}

impl SubmissionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Submitted => "submitted",
            Self::Processed => "processed",
            Self::Voided => "voided",
        }
    }
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "submitted" => Ok(Self::Submitted),
            "processed" => Ok(Self::Processed),
            "voided" => Ok(Self::Voided),
            other => Err(ModelError::InvalidSubmissionStatus(other.to_string())),
        }
    }
}

/// 表单提交（重塑自 EOS `enterprise_form_submissions`·form_data 已过校验引擎）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormSubmission {
    pub submission_id: String,
    pub organization_id: String,
    pub template_id: String,
    pub submitted_by: PrincipalRef,
    pub form_data: serde_json::Value,
    pub status: SubmissionStatus,
    /// 来源填写链接 token（匿名 / 外部填写时记录·内部直填为 None）。
    pub via_link_token: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 填写链接状态（重塑自 EOS `enterprise_form_fill_links.status`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillLinkStatus {
    Active,
    Disabled,
}

impl FillLinkStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Disabled => "disabled",
        }
    }
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "active" => Ok(Self::Active),
            "disabled" => Ok(Self::Disabled),
            other => Err(ModelError::InvalidFillLinkStatus(other.to_string())),
        }
    }
}

/// 填写链接（重塑自 EOS `enterprise_form_fill_links`·token 可分享给外部匿名填写）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FillLink {
    pub link_id: String,
    pub organization_id: String,
    pub template_id: String,
    pub token: String,
    pub status: FillLinkStatus,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl FillLink {
    /// 链接当前是否可用于填写（active 且未过期）。
    pub fn is_usable(&self, now: DateTime<Utc>) -> bool {
        self.status == FillLinkStatus::Active && self.expires_at.map(|e| e > now).unwrap_or(true)
    }
}

// ---------------- 低代码（轻量·数据驱动·不贪大） ----------------

/// 低代码数据模型（重塑自 EOS `enterprise_low_code_data_models`）。
///
/// `schema` 复用表单字段定义（数据驱动：一个低代码"业务对象"= 一组字段 + 校验）。
/// `views` 只存视图 JSON 描述（列表 / 看板配置等·本 crate 不渲染·标桩）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DataModel {
    pub model_id: String,
    pub organization_id: String,
    /// 模型名（org 内唯一·EOS UNIQUE(org, name)）。
    pub name: String,
    /// 字段定义（数据驱动·复用表单校验引擎）。
    pub fields: Vec<FieldDef>,
    /// 视图描述（不解释·原样存取·标桩：无渲染运行时）。
    pub views: serde_json::Value,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 低代码数据记录（数据模型的一行实例·data 已过模型字段校验）。
///
/// EOS 未建记录表（只有 data_models 表壳）·本 crate 补一张通用记录表（数据驱动·model_id + data JSON）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DataRecord {
    pub record_id: String,
    pub organization_id: String,
    pub model_id: String,
    pub data: serde_json::Value,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

// ---------------- 自动化（触发→动作·骨架） ----------------

/// 自动化触发类型（重塑自 EOS `trigger_type`·枚举化）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerType {
    /// 表单提交时触发。
    FormSubmitted,
    /// 数据记录创建时触发。
    RecordCreated,
    /// 数据记录更新时触发。
    RecordUpdated,
}

impl TriggerType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::FormSubmitted => "form_submitted",
            Self::RecordCreated => "record_created",
            Self::RecordUpdated => "record_updated",
        }
    }
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "form_submitted" => Ok(Self::FormSubmitted),
            "record_created" => Ok(Self::RecordCreated),
            "record_updated" => Ok(Self::RecordUpdated),
            other => Err(ModelError::InvalidTriggerType(other.to_string())),
        }
    }
}

/// 简单字段条件（增强重塑·EOS trigger_config 是裸 JSON·此处给出最小可判定结构）。
///
/// 仅支持"某字段 等于 / 不等于 / 存在"——刻意不做复杂表达式 DSL（不贪大）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum FieldCondition {
    /// 字段值等于给定 JSON 值。
    Eq { field: String, value: serde_json::Value },
    /// 字段值不等于给定 JSON 值。
    Ne { field: String, value: serde_json::Value },
    /// 字段存在（非 null）。
    Exists { field: String },
}

impl FieldCondition {
    /// 在一个事件 payload（JSON object）上判定条件是否成立。
    pub fn matches(&self, payload: &serde_json::Value) -> bool {
        match self {
            FieldCondition::Eq { field, value } => {
                payload.get(field).map(|v| v == value).unwrap_or(false)
            }
            FieldCondition::Ne { field, value } => {
                // 不存在视为 != （与目标值不同）。
                payload.get(field).map(|v| v != value).unwrap_or(true)
            }
            FieldCondition::Exists { field } => {
                payload.get(field).map(|v| !v.is_null()).unwrap_or(false)
            }
        }
    }
}

/// 自动化触发定义（触发类型 + 限定来源 + 全部条件 AND 成立）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutomationTrigger {
    pub trigger_type: TriggerType,
    /// 限定来源对象 id（template_id / model_id·None 表示任意来源）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    /// 触发条件（全部 AND·空则只看 trigger_type + source_id）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<FieldCondition>,
}

impl AutomationTrigger {
    /// 判定一个事件是否命中本触发器。
    ///
    /// `event_type` / `event_source_id` 来自实际发生的事件，`payload` 是事件数据
    /// （表单 form_data / 记录 data）。trigger_type 必须相符、source_id 若设则必须相符、
    /// 全部 conditions 必须 AND 成立。
    pub fn matches(
        &self,
        event_type: TriggerType,
        event_source_id: &str,
        payload: &serde_json::Value,
    ) -> bool {
        if self.trigger_type != event_type {
            return false;
        }
        if let Some(src) = &self.source_id {
            if src != event_source_id {
                return false;
            }
        }
        self.conditions.iter().all(|c| c.matches(payload))
    }
}

/// 自动化动作（只描述意图·真正执行留桩·不在本 crate 落地）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AutomationAction {
    /// 发起一条审批（指向 office-approval template_key·执行由编排层接·桩）。
    StartApproval { template_key: String },
    /// 发通知（收件人 + 文案·执行接 MAIL / IM·桩）。
    Notify { to: String, message: String },
    /// 写一条数据记录（目标 model_id·执行由编排层接·桩）。
    CreateRecord { model_id: String },
    /// Webhook 回调（url·执行接出站 HTTP·桩）。
    Webhook { url: String },
}

impl AutomationAction {
    /// 动作种类稳定串（落审计 / 日志用）。
    pub fn kind(&self) -> &'static str {
        match self {
            Self::StartApproval { .. } => "start_approval",
            Self::Notify { .. } => "notify",
            Self::CreateRecord { .. } => "create_record",
            Self::Webhook { .. } => "webhook",
        }
    }
}

/// 自动化规则状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleStatus {
    Active,
    Disabled,
}

impl RuleStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Disabled => "disabled",
        }
    }
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "active" => Ok(Self::Active),
            "disabled" => Ok(Self::Disabled),
            other => Err(ModelError::InvalidRuleStatus(other.to_string())),
        }
    }
}

/// 自动化规则（重塑自 EOS `enterprise_low_code_automation_rules`·trigger/action 结构化）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutomationRule {
    pub rule_id: String,
    pub organization_id: String,
    /// 规则名（org 内唯一·EOS UNIQUE(org, name)）。
    pub name: String,
    pub trigger: AutomationTrigger,
    pub action: AutomationAction,
    pub status: RuleStatus,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 自动化运行状态（重塑自 EOS `enterprise_low_code_automation_runs.status`·骨架状态机）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// 已入队（命中触发·待执行动作）。
    Queued,
    /// 执行中。
    Running,
    /// 成功。
    Succeeded,
    /// 失败。
    Failed,
}

impl RunStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
        }
    }
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            other => Err(ModelError::InvalidRunStatus(other.to_string())),
        }
    }
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed)
    }
    /// 运行状态机合法转移（queued→running→succeeded/failed·queued 可直接 failed[校验/匹配失败]）。
    pub fn can_transition_to(&self, to: RunStatus) -> bool {
        use RunStatus::*;
        matches!(
            (self, to),
            (Queued, Running)
                | (Queued, Failed)
                | (Running, Succeeded)
                | (Running, Failed)
        )
    }
}

/// 自动化运行记录（重塑自 EOS `enterprise_low_code_automation_runs`·骨架·动作执行结果留桩）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutomationRun {
    pub run_id: String,
    pub organization_id: String,
    pub rule_id: String,
    /// 幂等键（同 rule 同 key 只跑一次·重塑 EOS UNIQUE(org, rule, idempotency_key)）。
    pub idempotency_key: String,
    pub trigger_payload: serde_json::Value,
    pub status: RunStatus,
    pub result_payload: Option<serde_json::Value>,
    pub error_code: Option<String>,
    pub requested_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

/// 领域类型错误。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ModelError {
    #[error("invalid control type: {0}")]
    InvalidControlType(String),
    #[error("invalid submission status: {0}")]
    InvalidSubmissionStatus(String),
    #[error("invalid fill link status: {0}")]
    InvalidFillLinkStatus(String),
    #[error("invalid trigger type: {0}")]
    InvalidTriggerType(String),
    #[error("invalid rule status: {0}")]
    InvalidRuleStatus(String),
    #[error("invalid run status: {0}")]
    InvalidRunStatus(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_type_roundtrip() {
        for c in [
            ControlType::Text,
            ControlType::Textarea,
            ControlType::Number,
            ControlType::Boolean,
            ControlType::Date,
            ControlType::Select,
            ControlType::MultiSelect,
        ] {
            assert_eq!(ControlType::parse(c.as_str()).unwrap(), c);
        }
        assert!(ControlType::parse("bogus").is_err());
    }

    #[test]
    fn status_enums_roundtrip() {
        assert_eq!(
            SubmissionStatus::parse("submitted").unwrap(),
            SubmissionStatus::Submitted
        );
        assert!(SubmissionStatus::parse("x").is_err());
        assert_eq!(FillLinkStatus::parse("active").unwrap(), FillLinkStatus::Active);
        assert_eq!(TriggerType::parse("form_submitted").unwrap(), TriggerType::FormSubmitted);
        assert_eq!(RuleStatus::parse("disabled").unwrap(), RuleStatus::Disabled);
        for s in [RunStatus::Queued, RunStatus::Running, RunStatus::Succeeded, RunStatus::Failed] {
            assert_eq!(RunStatus::parse(s.as_str()).unwrap(), s);
        }
    }

    #[test]
    fn run_status_transitions() {
        use RunStatus::*;
        assert!(Queued.can_transition_to(Running));
        assert!(Queued.can_transition_to(Failed));
        assert!(Running.can_transition_to(Succeeded));
        assert!(Running.can_transition_to(Failed));
        assert!(!Succeeded.can_transition_to(Running));
        assert!(!Queued.can_transition_to(Succeeded));
        assert!(Failed.is_terminal());
        assert!(!Queued.is_terminal());
    }

    #[test]
    fn fill_link_usable() {
        let now = Utc::now();
        let base = FillLink {
            link_id: "l1".into(),
            organization_id: "org".into(),
            template_id: "t1".into(),
            token: "tok".into(),
            status: FillLinkStatus::Active,
            expires_at: None,
            created_by: PrincipalRef::person("u"),
            created_at: now,
            updated_at: now,
        };
        assert!(base.is_usable(now));
        let mut disabled = base.clone();
        disabled.status = FillLinkStatus::Disabled;
        assert!(!disabled.is_usable(now));
        let mut expired = base.clone();
        expired.expires_at = Some(now - chrono::Duration::seconds(1));
        assert!(!expired.is_usable(now));
        let mut future = base;
        future.expires_at = Some(now + chrono::Duration::hours(1));
        assert!(future.is_usable(now));
    }

    #[test]
    fn field_condition_matches() {
        let payload = serde_json::json!({"amount": 100, "name": "alice", "note": null});
        assert!(FieldCondition::Eq {
            field: "amount".into(),
            value: serde_json::json!(100)
        }
        .matches(&payload));
        assert!(!FieldCondition::Eq {
            field: "amount".into(),
            value: serde_json::json!(200)
        }
        .matches(&payload));
        assert!(FieldCondition::Ne {
            field: "amount".into(),
            value: serde_json::json!(200)
        }
        .matches(&payload));
        // 不存在的字段 Ne 视为成立
        assert!(FieldCondition::Ne {
            field: "missing".into(),
            value: serde_json::json!(1)
        }
        .matches(&payload));
        assert!(FieldCondition::Exists { field: "name".into() }.matches(&payload));
        // null 视为不存在
        assert!(!FieldCondition::Exists { field: "note".into() }.matches(&payload));
        assert!(!FieldCondition::Exists { field: "missing".into() }.matches(&payload));
    }

    #[test]
    fn automation_trigger_matches() {
        let trig = AutomationTrigger {
            trigger_type: TriggerType::FormSubmitted,
            source_id: Some("tpl-1".into()),
            conditions: vec![FieldCondition::Eq {
                field: "kind".into(),
                value: serde_json::json!("expense"),
            }],
        };
        let payload = serde_json::json!({"kind": "expense"});
        assert!(trig.matches(TriggerType::FormSubmitted, "tpl-1", &payload));
        // 错的 trigger_type
        assert!(!trig.matches(TriggerType::RecordCreated, "tpl-1", &payload));
        // 错的 source
        assert!(!trig.matches(TriggerType::FormSubmitted, "tpl-2", &payload));
        // 条件不成立
        assert!(!trig.matches(
            TriggerType::FormSubmitted,
            "tpl-1",
            &serde_json::json!({"kind": "leave"})
        ));
        // source_id=None 任意来源命中
        let any = AutomationTrigger {
            trigger_type: TriggerType::FormSubmitted,
            source_id: None,
            conditions: vec![],
        };
        assert!(any.matches(TriggerType::FormSubmitted, "anything", &payload));
    }

    #[test]
    fn action_kind() {
        assert_eq!(
            AutomationAction::StartApproval {
                template_key: "x".into()
            }
            .kind(),
            "start_approval"
        );
        assert_eq!(
            AutomationAction::Notify {
                to: "a".into(),
                message: "m".into()
            }
            .kind(),
            "notify"
        );
    }
}
