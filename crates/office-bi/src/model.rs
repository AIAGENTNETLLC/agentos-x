//! BI 领域类型 + 纯校验逻辑（纯类型 + 纯函数·无 DB 依赖·可单测）。
//!
//! 重塑自 EOS `enterprise_bi_metric_definitions` / `enterprise_bi_dashboards` /
//! `enterprise_report_templates` / `enterprise_announcements`（migration 0021/0085）。
//! 单机本地删多租户 org 外壳 + 删 datasource/掩码/导出审批/query_execution 重壳：
//! - EOS 是多库联邦 + 行级掩码 + 导出审批 + 异步 query execution；
//! - AgentOS X 单机内置 PG 自洽：BI 只读本机 office schema 视图、无跨库、无掩码、无导出审批。
//!
//! 本 crate 把 BI 收敛到四个轻骨架概念：
//! - [`Dataset`]：数据集定义（一条只读 SQL 模板·查内置 PG 各 office schema 的视图）。
//! - [`Metric`]：指标定义（聚合定义·指向数据集的某列 + 聚合算子）。
//! - [`Dashboard`]：仪表板（卡片布局·每张卡片引用一个指标）。
//! - [`Announcement`]：公告（重塑 EOS 0021·删 read_count 复杂统计·只留发布/归档）。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// principal 引用（人 / agent 对等·`person:<uuid>` / `agent:<uuid>`）。
///
/// 与 office-approval 的 `PrincipalRef` 同形（各 crate 自持·避免跨 crate 强耦合）。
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

/// 聚合算子（重塑自 EOS `aggregation` 字段·单机本地只留常用 5 种）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aggregation {
    /// 计数（COUNT·column 可为 `*`）。
    Count,
    /// 求和（SUM·要求数值列）。
    Sum,
    /// 平均（AVG·要求数值列）。
    Avg,
    /// 最小值。
    Min,
    /// 最大值。
    Max,
}

impl Aggregation {
    /// 稳定字符串（落库值）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Sum => "sum",
            Self::Avg => "avg",
            Self::Min => "min",
            Self::Max => "max",
        }
    }

    /// 从落库字符串解析。
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "count" => Ok(Self::Count),
            "sum" => Ok(Self::Sum),
            "avg" => Ok(Self::Avg),
            "min" => Ok(Self::Min),
            "max" => Ok(Self::Max),
            other => Err(ModelError::InvalidAggregation(other.to_string())),
        }
    }

    /// 对应的 SQL 函数名（拼聚合查询用）。
    pub fn sql_fn(&self) -> &'static str {
        match self {
            Self::Count => "COUNT",
            Self::Sum => "SUM",
            Self::Avg => "AVG",
            Self::Min => "MIN",
            Self::Max => "MAX",
        }
    }
}

/// 启用状态（数据集 / 指标 / 仪表板 / 公告通用·active / archived）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BiStatus {
    Active,
    Archived,
}

impl BiStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archived => "archived",
        }
    }

    pub fn parse(s: &str) -> Result<Self, ModelError> {
        match s {
            "active" => Ok(Self::Active),
            "archived" => Ok(Self::Archived),
            other => Err(ModelError::InvalidStatus(other.to_string())),
        }
    }
}

/// 数据集定义（一条只读 SQL 模板·查内置 PG 各 office schema 的视图）。
///
/// 重塑自 EOS `enterprise_bi_metric_definitions.query_template` + datasource·单机本地无跨库
/// datasource 概念：数据集直接持一条只读 SQL（对内置 PG 的 office/approval/hr/... schema 视图）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Dataset {
    pub dataset_id: String,
    /// 组织号（实例级常量·来自 InstanceContext）。
    pub organization_id: String,
    /// 业务键（同实例内唯一·如 `approval_instances`）。
    pub dataset_key: String,
    pub name: String,
    pub description: Option<String>,
    /// 只读 SQL 模板（查内置 PG 视图·指标在此基础上套聚合）。
    pub sql_template: String,
    pub status: BiStatus,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 指标定义（聚合定义·指向数据集的某列 + 聚合算子）。
///
/// 重塑自 EOS `enterprise_bi_metric_definitions`（删 datasource_id / masking_policy /
/// query_execution）。单机本地指标 = 数据集 + 列 + 聚合算子，渲染时拼成
/// `SELECT <fn>(<column>) FROM (<dataset.sql_template>) AS ds`。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Metric {
    pub metric_id: String,
    pub organization_id: String,
    /// 业务键（同实例内唯一·如 `pending_approvals`）。
    pub metric_key: String,
    pub name: String,
    pub description: Option<String>,
    /// 引用的数据集业务键。
    pub dataset_key: String,
    /// 聚合算子。
    pub aggregation: Aggregation,
    /// 聚合列（`Count` 时可为 `*`·其余必须是具体数值列名）。
    pub column: String,
    /// 单位（可选·如 `元` / `人` / `单`·UI 展示用）。
    pub unit: Option<String>,
    pub status: BiStatus,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Metric {
    /// 校验指标定义合法性（纯函数·不碰 DB）。
    ///
    /// - 业务键 / 数据集键 / 列名非空。
    /// - 非 `Count` 聚合不允许 `*` 列（SUM(*)/AVG(*) 无意义）。
    pub fn validate(&self) -> Result<(), ModelError> {
        if self.metric_key.trim().is_empty() {
            return Err(ModelError::EmptyField("metric_key"));
        }
        if self.dataset_key.trim().is_empty() {
            return Err(ModelError::EmptyField("dataset_key"));
        }
        if self.column.trim().is_empty() {
            return Err(ModelError::EmptyField("column"));
        }
        if self.aggregation != Aggregation::Count && self.column.trim() == "*" {
            return Err(ModelError::StarColumnRequiresCount);
        }
        Ok(())
    }
}

/// 仪表板单张卡片（引用一个指标·带布局坐标）。
///
/// 重塑自 EOS `enterprise_bi_dashboards.layout`（JSON·单机本地把卡片建成强类型 Vec）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardCard {
    /// 卡片标题（UI 展示·可与指标名不同）。
    pub title: String,
    /// 引用的指标业务键。
    pub metric_key: String,
    /// 网格行（0 起）。
    pub row: u32,
    /// 网格列（0 起）。
    pub col: u32,
    /// 跨列宽（1 起·栅格单位）。
    pub width: u32,
    /// 跨行高（1 起·栅格单位）。
    pub height: u32,
}

impl DashboardCard {
    /// 一张占 1x1 的卡片（最常见）。
    pub fn unit(title: impl Into<String>, metric_key: impl Into<String>, row: u32, col: u32) -> Self {
        Self {
            title: title.into(),
            metric_key: metric_key.into(),
            row,
            col,
            width: 1,
            height: 1,
        }
    }

    /// 校验卡片合法性（宽高 ≥ 1·指标键 / 标题非空）。
    pub fn validate(&self) -> Result<(), ModelError> {
        if self.title.trim().is_empty() {
            return Err(ModelError::EmptyField("card.title"));
        }
        if self.metric_key.trim().is_empty() {
            return Err(ModelError::EmptyField("card.metric_key"));
        }
        if self.width == 0 || self.height == 0 {
            return Err(ModelError::ZeroCardSpan);
        }
        Ok(())
    }
}

/// 仪表板（卡片布局·引用指标）。
///
/// 重塑自 EOS `enterprise_bi_dashboards`（删 source_metric_ids 冗余·卡片本身已带 metric_key）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Dashboard {
    pub dashboard_id: String,
    pub organization_id: String,
    pub dashboard_key: String,
    pub name: String,
    pub description: Option<String>,
    /// 卡片布局（按 row/col 排布）。
    pub cards: Vec<DashboardCard>,
    pub status: BiStatus,
    pub owner: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Dashboard {
    /// 校验仪表板合法性（纯函数）：
    /// - 业务键非空、至少一张卡片。
    /// - 每张卡片自身合法。
    /// - 不允许两张卡片落在同一 (row,col) 起点（避免重叠歧义·最小校验·不做全面积冲突检测）。
    pub fn validate(&self) -> Result<(), ModelError> {
        if self.dashboard_key.trim().is_empty() {
            return Err(ModelError::EmptyField("dashboard_key"));
        }
        if self.cards.is_empty() {
            return Err(ModelError::EmptyDashboard);
        }
        let mut seen = std::collections::BTreeSet::new();
        for card in &self.cards {
            card.validate()?;
            if !seen.insert((card.row, card.col)) {
                return Err(ModelError::DuplicateCardOrigin {
                    row: card.row,
                    col: card.col,
                });
            }
        }
        Ok(())
    }
}

/// 公告（重塑 EOS 0021 `enterprise_announcements`·删 read_count / reads 明细复杂统计）。
///
/// 单机本地公告只留发布 / 归档两态 + 正文 + 发布人。已读统计等通知语义后续按需补。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Announcement {
    pub announcement_id: String,
    pub organization_id: String,
    pub title: String,
    /// 正文（纯文本 / Markdown·UI 自行渲染）。
    pub body: String,
    /// published / archived（复用 BiStatus 的 active 表"published"·archived 表"撤下"）。
    pub status: BiStatus,
    pub published_by: PrincipalRef,
    pub published_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 领域类型错误。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ModelError {
    #[error("invalid aggregation: {0}")]
    InvalidAggregation(String),
    #[error("invalid status: {0}")]
    InvalidStatus(String),
    #[error("field must not be empty: {0}")]
    EmptyField(&'static str),
    #[error("non-count aggregation cannot use '*' column")]
    StarColumnRequiresCount,
    #[error("dashboard must have at least one card")]
    EmptyDashboard,
    #[error("dashboard card span (width/height) must be >= 1")]
    ZeroCardSpan,
    #[error("duplicate card origin at (row={row}, col={col})")]
    DuplicateCardOrigin { row: u32, col: u32 },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        Utc::now()
    }

    #[test]
    fn aggregation_roundtrip_and_sql_fn() {
        for a in [
            Aggregation::Count,
            Aggregation::Sum,
            Aggregation::Avg,
            Aggregation::Min,
            Aggregation::Max,
        ] {
            assert_eq!(Aggregation::parse(a.as_str()).unwrap(), a);
        }
        assert!(Aggregation::parse("median").is_err());
        assert_eq!(Aggregation::Count.sql_fn(), "COUNT");
        assert_eq!(Aggregation::Sum.sql_fn(), "SUM");
    }

    #[test]
    fn bi_status_roundtrip() {
        assert_eq!(BiStatus::parse("active").unwrap(), BiStatus::Active);
        assert_eq!(BiStatus::parse("archived").unwrap(), BiStatus::Archived);
        assert!(BiStatus::parse("draft").is_err());
    }

    fn sample_metric(agg: Aggregation, column: &str) -> Metric {
        Metric {
            metric_id: "m1".into(),
            organization_id: "org-1".into(),
            metric_key: "pending_approvals".into(),
            name: "待审批数".into(),
            description: None,
            dataset_key: "approvals".into(),
            aggregation: agg,
            column: column.into(),
            unit: Some("单".into()),
            status: BiStatus::Active,
            created_by: PrincipalRef::person("admin"),
            created_at: now(),
            updated_at: now(),
        }
    }

    #[test]
    fn metric_validate_ok_and_star_rules() {
        // COUNT(*) 合法
        assert!(sample_metric(Aggregation::Count, "*").validate().is_ok());
        // COUNT(column) 合法
        assert!(sample_metric(Aggregation::Count, "id").validate().is_ok());
        // SUM(*) 非法
        assert_eq!(
            sample_metric(Aggregation::Sum, "*").validate().unwrap_err(),
            ModelError::StarColumnRequiresCount
        );
        // SUM(amount) 合法
        assert!(sample_metric(Aggregation::Sum, "amount").validate().is_ok());
    }

    #[test]
    fn metric_validate_empty_fields() {
        let mut m = sample_metric(Aggregation::Sum, "amount");
        m.metric_key = "  ".into();
        assert_eq!(m.validate().unwrap_err(), ModelError::EmptyField("metric_key"));
        let mut m = sample_metric(Aggregation::Sum, "amount");
        m.dataset_key = "".into();
        assert_eq!(m.validate().unwrap_err(), ModelError::EmptyField("dataset_key"));
        let mut m = sample_metric(Aggregation::Sum, "");
        assert_eq!(m.validate().unwrap_err(), ModelError::EmptyField("column"));
    }

    #[test]
    fn dashboard_card_unit_and_validate() {
        let c = DashboardCard::unit("待审批", "pending_approvals", 0, 0);
        assert_eq!(c.width, 1);
        assert_eq!(c.height, 1);
        assert!(c.validate().is_ok());
        // 0 跨度非法
        let mut bad = c.clone();
        bad.width = 0;
        assert_eq!(bad.validate().unwrap_err(), ModelError::ZeroCardSpan);
        // 空标题非法
        let mut bad = c.clone();
        bad.title = " ".into();
        assert_eq!(bad.validate().unwrap_err(), ModelError::EmptyField("card.title"));
    }

    fn sample_dashboard(cards: Vec<DashboardCard>) -> Dashboard {
        Dashboard {
            dashboard_id: "d1".into(),
            organization_id: "org-1".into(),
            dashboard_key: "ops".into(),
            name: "运营看板".into(),
            description: None,
            cards,
            status: BiStatus::Active,
            owner: PrincipalRef::agent("ops-agent"),
            created_at: now(),
            updated_at: now(),
        }
    }

    #[test]
    fn dashboard_validate_ok() {
        let d = sample_dashboard(vec![
            DashboardCard::unit("待审批", "pending_approvals", 0, 0),
            DashboardCard::unit("在职人数", "headcount", 0, 1),
        ]);
        assert!(d.validate().is_ok());
    }

    #[test]
    fn dashboard_validate_empty_and_duplicate_origin() {
        // 空仪表板非法
        assert_eq!(
            sample_dashboard(vec![]).validate().unwrap_err(),
            ModelError::EmptyDashboard
        );
        // 两卡同起点非法
        let d = sample_dashboard(vec![
            DashboardCard::unit("a", "m1", 0, 0),
            DashboardCard::unit("b", "m2", 0, 0),
        ]);
        assert_eq!(
            d.validate().unwrap_err(),
            ModelError::DuplicateCardOrigin { row: 0, col: 0 }
        );
    }
}
