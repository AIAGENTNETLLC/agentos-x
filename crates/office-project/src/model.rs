//! 项目 / OKR / 绩效领域类型 + 状态机合法性校验（纯类型 + 纯函数·无 DB 依赖·可单测）。
//!
//! 重写自 EOS control-plane `enterprise_projects`（0023）/ `enterprise_work_items` +
//! `enterprise_milestones` + `enterprise_okr_objectives`（0028）/ `enterprise_performance_*`
//! （0083）的领域形状，**删多租户字段**、把状态流转固化为合法性函数（EOS 散在 handler 里
//! 隐式校验，本 crate 显式建模）。

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// principal 引用（人 / agent 对等·`person:<uuid>` / `agent:<uuid>`）。
///
/// 重写自 EOS 各表的 `*_principal_id` + `*_principal_type` 双列。AgentOS X 单租户下
/// 只认 principal_ref、不查组织成员表（成员校验是 HR crate 的边界·与 office-approval 一致）。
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

// ============================== 项目 ==============================

/// 项目状态机（重写自 EOS `enterprise_projects.status` 自由字符串·此处显式建模）。
///
/// - `planning`：规划中（尚未启动·EOS 无此态·单租户第一性补：项目先规划后启动更贴实务）。
/// - `active`：进行中（EOS 默认态 'active'）。
/// - `on_hold`：挂起（暂停·可恢复）。
/// - `completed`：完成（终态）。
/// - `cancelled`：取消（终态）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    Planning,
    Active,
    OnHold,
    Completed,
    Cancelled,
}

impl ProjectStatus {
    /// 稳定字符串（落库值）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Planning => "planning",
            Self::Active => "active",
            Self::OnHold => "on_hold",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }

    /// 从落库字符串解析。
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "planning" => Ok(Self::Planning),
            "active" => Ok(Self::Active),
            "on_hold" => Ok(Self::OnHold),
            "completed" => Ok(Self::Completed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(ModelError::InvalidProjectStatus(other.to_string())),
        }
    }

    /// 是否终态（不可再流转）。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled)
    }

    /// 校验项目状态流转是否合法。
    ///
    /// 合法：planning↔active / active↔on_hold / planning→cancelled / active→completed /
    /// active→cancelled / on_hold→active / on_hold→cancelled。
    /// 非法：任何终态再转、completed↔cancelled 互转、planning→completed（未启动不能直接完成）。
    pub fn can_transition_to(&self, to: ProjectStatus) -> bool {
        use ProjectStatus::*;
        matches!(
            (self, to),
            (Planning, Active)
                | (Planning, Cancelled)
                | (Active, Planning)
                | (Active, OnHold)
                | (Active, Completed)
                | (Active, Cancelled)
                | (OnHold, Active)
                | (OnHold, Cancelled)
        )
    }
}

/// 项目（重写自 EOS `enterprise_projects`·删 org 外键 / space_id 多租户耦合）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub project_id: String,
    /// 组织号（实例级常量·来自 InstanceContext）。
    pub organization_id: String,
    pub name: String,
    pub description: Option<String>,
    pub status: ProjectStatus,
    /// 负责人。
    pub owner: PrincipalRef,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    /// 进度 0.0~1.0（由工作项 / 里程碑聚合算出·见 [`crate::engine::project_progress`]）。
    pub progress: f64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 工作项类型（重写自 EOS `enterprise_work_items.item_type`·自由字符串→枚举）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkItemType {
    /// 史诗（最大粒度·可挂多 story）。
    Epic,
    /// 用户故事 / 需求。
    Story,
    /// 任务（EOS 默认 'task'）。
    Task,
    /// 缺陷。
    Bug,
}

impl WorkItemType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Epic => "epic",
            Self::Story => "story",
            Self::Task => "task",
            Self::Bug => "bug",
        }
    }
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "epic" => Ok(Self::Epic),
            "story" => Ok(Self::Story),
            "task" => Ok(Self::Task),
            "bug" => Ok(Self::Bug),
            other => Err(ModelError::InvalidWorkItemType(other.to_string())),
        }
    }
}

/// 工作项状态机（重写自 EOS `enterprise_work_items.status` 默认 'backlog'·显式建模）。
///
/// - `backlog`：待办池（EOS 默认）。
/// - `todo`：已排期待开始。
/// - `in_progress`：进行中。
/// - `in_review`：评审中。
/// - `done`：完成（终态·计入进度分子）。
/// - `cancelled`：取消（终态·不计入进度分母）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkItemStatus {
    Backlog,
    Todo,
    InProgress,
    InReview,
    Done,
    Cancelled,
}

impl WorkItemStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::Todo => "todo",
            Self::InProgress => "in_progress",
            Self::InReview => "in_review",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
        }
    }
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "backlog" => Ok(Self::Backlog),
            "todo" => Ok(Self::Todo),
            "in_progress" => Ok(Self::InProgress),
            "in_review" => Ok(Self::InReview),
            "done" => Ok(Self::Done),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(ModelError::InvalidWorkItemStatus(other.to_string())),
        }
    }

    /// 是否终态。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Done | Self::Cancelled)
    }

    /// 是否计入项目进度分母（cancelled 不计·done 计分子）。
    pub fn counts_toward_progress(&self) -> bool {
        !matches!(self, Self::Cancelled)
    }

    /// 校验工作项状态流转是否合法（看板向前推进 + 允许回退一格 + 任意态可取消）。
    ///
    /// 合法：相邻态前进（backlog→todo→in_progress→in_review→done）+ 回退一格
    /// （done→in_review→in_progress→todo）+ 任意非终态→cancelled + cancelled→backlog（重开）。
    /// 非法：跨多格跳变（如 backlog→done）、done→backlog 直跳、自转。
    pub fn can_transition_to(&self, to: WorkItemStatus) -> bool {
        use WorkItemStatus::*;
        matches!(
            (self, to),
            // 前进
            (Backlog, Todo)
                | (Todo, InProgress)
                | (InProgress, InReview)
                | (InReview, Done)
                // 回退一格
                | (Todo, Backlog)
                | (InProgress, Todo)
                | (InReview, InProgress)
                | (Done, InReview)
                // 取消
                | (Backlog, Cancelled)
                | (Todo, Cancelled)
                | (InProgress, Cancelled)
                | (InReview, Cancelled)
                // 重开
                | (Cancelled, Backlog)
        )
    }
}

/// 工作项优先级（重写自 EOS `enterprise_work_items.priority` 默认 'medium'）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkItemPriority {
    Low,
    Medium,
    High,
    Urgent,
}

impl WorkItemPriority {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Urgent => "urgent",
        }
    }
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "low" => Ok(Self::Low),
            "medium" => Ok(Self::Medium),
            "high" => Ok(Self::High),
            "urgent" => Ok(Self::Urgent),
            other => Err(ModelError::InvalidWorkItemPriority(other.to_string())),
        }
    }
}

/// 工作项（重写自 EOS `enterprise_work_items`·删 org 外键·保留父子 parent_id 层级）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkItem {
    pub work_item_id: String,
    pub organization_id: String,
    pub project_id: String,
    pub item_type: WorkItemType,
    pub title: String,
    pub description: Option<String>,
    pub status: WorkItemStatus,
    pub priority: WorkItemPriority,
    pub assignee: Option<PrincipalRef>,
    /// 父工作项（epic→story→task 层级·EOS parent_id 自引用）。
    pub parent_id: Option<String>,
    pub due_date: Option<NaiveDate>,
    pub tags: Vec<String>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 里程碑状态（重写自 EOS `enterprise_milestones.status` 默认 'planned'）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MilestoneStatus {
    Planned,
    InProgress,
    Reached,
    Missed,
}

impl MilestoneStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::InProgress => "in_progress",
            Self::Reached => "reached",
            Self::Missed => "missed",
        }
    }
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "planned" => Ok(Self::Planned),
            "in_progress" => Ok(Self::InProgress),
            "reached" => Ok(Self::Reached),
            "missed" => Ok(Self::Missed),
            other => Err(ModelError::InvalidMilestoneStatus(other.to_string())),
        }
    }
}

/// 里程碑（重写自 EOS `enterprise_milestones`·删 org 外键·work_item_ids 关联工作项）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Milestone {
    pub milestone_id: String,
    pub organization_id: String,
    pub project_id: String,
    pub name: String,
    pub description: Option<String>,
    pub target_date: NaiveDate,
    pub status: MilestoneStatus,
    /// 关联工作项 id（里程碑覆盖的工作项·全 done 即可达）。
    pub work_item_ids: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

// ============================== OKR ==============================

/// 关键结果度量类型（EOS 把 key_results 整个塞 JSONB·本 crate 第一性显式建模）。
///
/// - `numeric`：数值型（current/target 任意单位·进度 = current/target）。
/// - `percentage`：百分比（0~100·进度 = current/100 或 current/target）。
/// - `boolean`：达成型（done=1.0 / 未达=0.0·target 恒 1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyResultMetric {
    Numeric,
    Percentage,
    Boolean,
}

impl KeyResultMetric {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Numeric => "numeric",
            Self::Percentage => "percentage",
            Self::Boolean => "boolean",
        }
    }
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "numeric" => Ok(Self::Numeric),
            "percentage" => Ok(Self::Percentage),
            "boolean" => Ok(Self::Boolean),
            other => Err(ModelError::InvalidKeyResultMetric(other.to_string())),
        }
    }
}

/// 关键结果（KR）。
///
/// EOS 把 `key_results` 整个存 JSONB 无结构；本 crate 第一性显式建模成强类型，
/// 进度由 [`KeyResult::progress`] 从 current/target + metric 纯函数算出。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyResult {
    pub kr_id: String,
    pub title: String,
    pub metric: KeyResultMetric,
    /// 起始基线值（进度从 start 算起·支持非 0 起点·EOS 无此概念）。
    pub start_value: f64,
    pub current_value: f64,
    pub target_value: f64,
    /// 权重（同目标下多 KR 加权聚合·默认 1.0）。
    pub weight: f64,
}

impl KeyResult {
    /// 计算本 KR 进度（0.0~1.0·钳制到合法区间）。
    ///
    /// - boolean：current>=target(=1) 即 1.0，否则 0.0。
    /// - numeric / percentage：(current - start) / (target - start)，钳制 [0,1]。
    ///   target==start 时退化：current>=target → 1.0 否则 0.0（避免除零）。
    pub fn progress(&self) -> f64 {
        match self.metric {
            KeyResultMetric::Boolean => {
                if self.current_value >= self.target_value {
                    1.0
                } else {
                    0.0
                }
            }
            KeyResultMetric::Numeric | KeyResultMetric::Percentage => {
                let span = self.target_value - self.start_value;
                if span == 0.0 {
                    if self.current_value >= self.target_value {
                        1.0
                    } else {
                        0.0
                    }
                } else {
                    let p = (self.current_value - self.start_value) / span;
                    p.clamp(0.0, 1.0)
                }
            }
        }
    }
}

/// OKR 周期（重写自 EOS `enterprise_okr_objectives.quarter` 自由字符串·此处规范季度键）。
///
/// 用 `YYYY-Qn`（如 `2026-Q2`）作为周期键·便于按周期聚合 / 对齐。保留自由字符串解析容错。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OkrPeriod(pub String);

impl OkrPeriod {
    /// 从年 + 季度构造规范周期键。
    pub fn quarter(year: i32, q: u8) -> Result<Self, ModelError> {
        if !(1..=4).contains(&q) {
            return Err(ModelError::InvalidOkrPeriod(format!("{year}-Q{q}")));
        }
        Ok(Self(format!("{year}-Q{q}")))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 目标（Objective·重写自 EOS `enterprise_okr_objectives`·KR 拆成强类型 + 父子对齐）。
///
/// EOS 只有可选 `project_id` 关联，无目标-目标对齐。本 crate 第一性补 `parent_objective_id`
/// 支持公司→部门→个人的 OKR 对齐树（进度自下而上不强制聚合·父目标可独立维护自己 KR）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Objective {
    pub objective_id: String,
    pub organization_id: String,
    pub title: String,
    pub owner: PrincipalRef,
    /// 关联项目（可选·EOS project_id）。
    pub project_id: Option<String>,
    /// 父目标（OKR 对齐树·公司→部门→个人·EOS 无）。
    pub parent_objective_id: Option<String>,
    pub period: OkrPeriod,
    /// 关键结果（强类型·EOS 是无结构 JSONB）。
    pub key_results: Vec<KeyResult>,
    /// 缓存进度（落库快照·由 [`crate::engine::objective_progress`] 重算后写回）。
    pub progress: f64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

// ============================== 绩效 ==============================

/// 绩效周期（重写自 EOS `enterprise_performance_*.period` 自由字符串）。
///
/// 自由字符串（如 `2026-H1` / `2026-Q2` / `2026`）·语义由实例约定·不强制格式（绩效周期
/// 比 OKR 季度更多样：半年 / 年 / 月）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PerfPeriod(pub String);

impl PerfPeriod {
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// KPI 状态（重写自 EOS `enterprise_performance_kpis.status` 默认 'active'）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KpiStatus {
    Active,
    Achieved,
    Missed,
    Cancelled,
}

impl KpiStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Achieved => "achieved",
            Self::Missed => "missed",
            Self::Cancelled => "cancelled",
        }
    }
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "active" => Ok(Self::Active),
            "achieved" => Ok(Self::Achieved),
            "missed" => Ok(Self::Missed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(ModelError::InvalidKpiStatus(other.to_string())),
        }
    }
}

/// KPI（重写自 EOS `enterprise_performance_kpis`·删 org 外键·保留 source_objective_id 溯源）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Kpi {
    pub kpi_id: String,
    pub organization_id: String,
    pub period: PerfPeriod,
    pub employee: PrincipalRef,
    pub manager: PrincipalRef,
    pub title: String,
    /// 度量键（如 `revenue` / `bug_rate`）。
    pub metric_key: String,
    pub target_value: f64,
    pub current_value: f64,
    pub unit: Option<String>,
    /// 权重（绩效评分加权·默认 1.0）。
    pub weight: f64,
    pub status: KpiStatus,
    /// 溯源 OKR 目标（KPI 由某 OKR 派生·EOS source_objective_id）。
    pub source_objective_id: Option<String>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Kpi {
    /// 本 KPI 达成率（0.0~1.0·current/target 钳制·target<=0 时退化）。
    pub fn attainment(&self) -> f64 {
        if self.target_value <= 0.0 {
            if self.current_value >= self.target_value {
                1.0
            } else {
                0.0
            }
        } else {
            (self.current_value / self.target_value).clamp(0.0, 1.0)
        }
    }
}

/// 绩效评审状态机（重写自 EOS `enterprise_performance_reviews.status` 默认 'in_progress'）。
///
/// - `draft`：草稿（EOS 无·第一性补：经理先起草再进入自评 / 评分）。
/// - `in_progress`：评审中（EOS 默认）。
/// - `submitted`：已提交评分（待确认）。
/// - `acknowledged`：员工已确认（终态）。
/// - `cancelled`：取消（终态）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    Draft,
    InProgress,
    Submitted,
    Acknowledged,
    Cancelled,
}

impl ReviewStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::InProgress => "in_progress",
            Self::Submitted => "submitted",
            Self::Acknowledged => "acknowledged",
            Self::Cancelled => "cancelled",
        }
    }
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "draft" => Ok(Self::Draft),
            "in_progress" => Ok(Self::InProgress),
            "submitted" => Ok(Self::Submitted),
            "acknowledged" => Ok(Self::Acknowledged),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(ModelError::InvalidReviewStatus(other.to_string())),
        }
    }

    /// 是否终态。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Acknowledged | Self::Cancelled)
    }

    /// 校验评审状态流转是否合法。
    ///
    /// 合法：draft→in_progress / in_progress→submitted / submitted→acknowledged /
    /// submitted→in_progress（打回重评）/ 任意非终态→cancelled。
    /// 非法：跳过 submitted 直接 acknowledged、终态再转、倒回 draft。
    pub fn can_transition_to(&self, to: ReviewStatus) -> bool {
        use ReviewStatus::*;
        matches!(
            (self, to),
            (Draft, InProgress)
                | (InProgress, Submitted)
                | (Submitted, Acknowledged)
                | (Submitted, InProgress)
                | (Draft, Cancelled)
                | (InProgress, Cancelled)
                | (Submitted, Cancelled)
        )
    }
}

/// 绩效评审（重写自 EOS `enterprise_performance_reviews`·删 org 外键 / bonus_coefficient 耦合）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PerformanceReview {
    pub review_id: String,
    pub organization_id: String,
    pub period: PerfPeriod,
    pub employee: PrincipalRef,
    pub manager: PrincipalRef,
    pub status: ReviewStatus,
    /// 综合评分（终态时定·0~5 或自定·提交时算 KPI 加权可作建议分）。
    pub overall_score: Option<f64>,
    pub summary: Option<String>,
    pub strengths: Vec<String>,
    pub improvements: Vec<String>,
    /// 纳入评审的 KPI id。
    pub kpi_ids: Vec<String>,
    /// 纳入评审的 OKR 目标 id。
    pub objective_ids: Vec<String>,
    pub created_by: PrincipalRef,
    pub completed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 1on1 状态（重写自 EOS `enterprise_performance_one_on_ones.status` 默认 'scheduled'）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OneOnOneStatus {
    Scheduled,
    Completed,
    Cancelled,
}

impl OneOnOneStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "scheduled" => Ok(Self::Scheduled),
            "completed" => Ok(Self::Completed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(ModelError::InvalidOneOnOneStatus(other.to_string())),
        }
    }
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled)
    }
    /// 合法：scheduled→completed / scheduled→cancelled。终态不可再转。
    pub fn can_transition_to(&self, to: OneOnOneStatus) -> bool {
        use OneOnOneStatus::*;
        matches!((self, to), (Scheduled, Completed) | (Scheduled, Cancelled))
    }
}

/// 1on1 谈话（重写自 EOS `enterprise_performance_one_on_ones`·删 org 外键）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OneOnOne {
    pub one_on_one_id: String,
    pub organization_id: String,
    pub period: PerfPeriod,
    pub employee: PrincipalRef,
    pub manager: PrincipalRef,
    pub scheduled_for: NaiveDate,
    pub status: OneOnOneStatus,
    pub agenda: Vec<String>,
    pub notes: Option<String>,
    pub action_items: Vec<String>,
    pub created_by: PrincipalRef,
    pub completed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 领域类型错误。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ModelError {
    #[error("invalid project status: {0}")]
    InvalidProjectStatus(String),
    #[error("invalid work item type: {0}")]
    InvalidWorkItemType(String),
    #[error("invalid work item status: {0}")]
    InvalidWorkItemStatus(String),
    #[error("invalid work item priority: {0}")]
    InvalidWorkItemPriority(String),
    #[error("invalid milestone status: {0}")]
    InvalidMilestoneStatus(String),
    #[error("invalid key result metric: {0}")]
    InvalidKeyResultMetric(String),
    #[error("invalid okr period: {0}")]
    InvalidOkrPeriod(String),
    #[error("invalid kpi status: {0}")]
    InvalidKpiStatus(String),
    #[error("invalid review status: {0}")]
    InvalidReviewStatus(String),
    #[error("invalid one_on_one status: {0}")]
    InvalidOneOnOneStatus(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_status_roundtrip_and_terminal() {
        for s in [
            ProjectStatus::Planning,
            ProjectStatus::Active,
            ProjectStatus::OnHold,
            ProjectStatus::Completed,
            ProjectStatus::Cancelled,
        ] {
            assert_eq!(ProjectStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(ProjectStatus::parse("bogus").is_err());
        assert!(!ProjectStatus::Active.is_terminal());
        assert!(ProjectStatus::Completed.is_terminal());
        assert!(ProjectStatus::Cancelled.is_terminal());
    }

    #[test]
    fn project_status_transitions() {
        use ProjectStatus::*;
        // 合法
        assert!(Planning.can_transition_to(Active));
        assert!(Active.can_transition_to(OnHold));
        assert!(OnHold.can_transition_to(Active));
        assert!(Active.can_transition_to(Completed));
        assert!(Active.can_transition_to(Cancelled));
        // 非法
        assert!(!Planning.can_transition_to(Completed)); // 未启动不能直接完成
        assert!(!Completed.can_transition_to(Active)); // 终态不可转
        assert!(!Completed.can_transition_to(Cancelled));
        assert!(!Active.can_transition_to(Active)); // 自转非法
    }

    #[test]
    fn work_item_status_transitions_and_progress_flags() {
        use WorkItemStatus::*;
        // 前进
        assert!(Backlog.can_transition_to(Todo));
        assert!(Todo.can_transition_to(InProgress));
        assert!(InProgress.can_transition_to(InReview));
        assert!(InReview.can_transition_to(Done));
        // 回退一格
        assert!(Done.can_transition_to(InReview));
        assert!(InProgress.can_transition_to(Todo));
        // 取消 + 重开
        assert!(InProgress.can_transition_to(Cancelled));
        assert!(Cancelled.can_transition_to(Backlog));
        // 非法跨格
        assert!(!Backlog.can_transition_to(Done));
        assert!(!Done.can_transition_to(Backlog));
        // 进度计入
        assert!(Done.counts_toward_progress());
        assert!(!Cancelled.counts_toward_progress());
        assert!(Done.is_terminal());
        assert!(!Backlog.is_terminal());
    }

    #[test]
    fn key_result_progress_numeric_clamped() {
        let kr = KeyResult {
            kr_id: "kr1".into(),
            title: "签约 100 单".into(),
            metric: KeyResultMetric::Numeric,
            start_value: 0.0,
            current_value: 40.0,
            target_value: 100.0,
            weight: 1.0,
        };
        assert!((kr.progress() - 0.4).abs() < 1e-9);
        // 超额钳到 1.0
        let mut over = kr.clone();
        over.current_value = 150.0;
        assert_eq!(over.progress(), 1.0);
        // 负向钳到 0.0
        let mut neg = kr.clone();
        neg.current_value = -10.0;
        assert_eq!(neg.progress(), 0.0);
    }

    #[test]
    fn key_result_progress_with_nonzero_start() {
        // 从基线 20 到目标 70·当前 45 → (45-20)/(70-20)=0.5
        let kr = KeyResult {
            kr_id: "kr2".into(),
            title: "留存率".into(),
            metric: KeyResultMetric::Percentage,
            start_value: 20.0,
            current_value: 45.0,
            target_value: 70.0,
            weight: 1.0,
        };
        assert!((kr.progress() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn key_result_progress_boolean_and_divzero() {
        let mut kr = KeyResult {
            kr_id: "kr3".into(),
            title: "上线 v2".into(),
            metric: KeyResultMetric::Boolean,
            start_value: 0.0,
            current_value: 0.0,
            target_value: 1.0,
            weight: 1.0,
        };
        assert_eq!(kr.progress(), 0.0);
        kr.current_value = 1.0;
        assert_eq!(kr.progress(), 1.0);
        // target==start 除零退化
        let degen = KeyResult {
            kr_id: "kr4".into(),
            title: "维持".into(),
            metric: KeyResultMetric::Numeric,
            start_value: 5.0,
            current_value: 5.0,
            target_value: 5.0,
            weight: 1.0,
        };
        assert_eq!(degen.progress(), 1.0);
    }

    #[test]
    fn okr_period_quarter() {
        assert_eq!(OkrPeriod::quarter(2026, 2).unwrap().as_str(), "2026-Q2");
        assert!(OkrPeriod::quarter(2026, 0).is_err());
        assert!(OkrPeriod::quarter(2026, 5).is_err());
    }

    #[test]
    fn kpi_attainment() {
        let kpi = Kpi {
            kpi_id: "k1".into(),
            organization_id: "org".into(),
            period: PerfPeriod::new("2026-H1"),
            employee: PrincipalRef::person("e1"),
            manager: PrincipalRef::person("m1"),
            title: "营收".into(),
            metric_key: "revenue".into(),
            target_value: 200.0,
            current_value: 150.0,
            unit: Some("万".into()),
            weight: 1.0,
            status: KpiStatus::Active,
            source_objective_id: None,
            created_by: PrincipalRef::person("m1"),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        assert!((kpi.attainment() - 0.75).abs() < 1e-9);
    }

    #[test]
    fn review_status_transitions() {
        use ReviewStatus::*;
        assert!(Draft.can_transition_to(InProgress));
        assert!(InProgress.can_transition_to(Submitted));
        assert!(Submitted.can_transition_to(Acknowledged));
        assert!(Submitted.can_transition_to(InProgress)); // 打回
        assert!(InProgress.can_transition_to(Cancelled));
        // 非法
        assert!(!InProgress.can_transition_to(Acknowledged)); // 跳过 submitted
        assert!(!Acknowledged.can_transition_to(InProgress)); // 终态
        assert!(!InProgress.can_transition_to(Draft)); // 倒回
        assert!(Acknowledged.is_terminal());
    }

    #[test]
    fn one_on_one_transitions() {
        use OneOnOneStatus::*;
        assert!(Scheduled.can_transition_to(Completed));
        assert!(Scheduled.can_transition_to(Cancelled));
        assert!(!Completed.can_transition_to(Scheduled));
        assert!(!Completed.can_transition_to(Cancelled));
        assert!(Completed.is_terminal());
    }

    #[test]
    fn principal_matches() {
        assert!(PrincipalRef::person("u1").matches(&PrincipalRef::person("u1")));
        assert!(!PrincipalRef::person("u1").matches(&PrincipalRef::agent("u1")));
    }
}
