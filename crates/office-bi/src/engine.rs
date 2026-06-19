//! BI 引擎纯逻辑（指标聚合 SQL 渲染 + 仪表板卡片解析）。
//!
//! 纯函数式·不碰 DB：输入数据集 + 指标定义，渲染出可执行的聚合 SQL；
//! 输入仪表板 + 指标集，解析出每张卡片对应的指标。便于单测，落库 / 执行在 [`crate::store`]。
//!
//! # 安全注记（诚实标注）
//! 数据集 SQL 模板与指标列名是**实例管理员录入的本机配置**（单机单租户·非外部用户输入），
//! 渲染时把数据集 SQL 包成子查询、聚合算子来自强类型枚举（非拼接字符串）。列名 / 子查询为
//! 配置可信来源。若未来开放给非管理员录入，需补列名白名单 / SQL 解析校验（本批次不做·标桩）。

use crate::model::{Dashboard, DashboardCard, Dataset, Metric, ModelError};

/// 引擎错误。
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BiEngineError {
    #[error("model error: {0}")]
    Model(#[from] ModelError),
    #[error("dataset key mismatch: metric references {metric_dataset}, got dataset {dataset_key}")]
    DatasetMismatch {
        metric_dataset: String,
        dataset_key: String,
    },
    #[error("metric not found for card: {0}")]
    MetricNotFoundForCard(String),
}

/// 渲染一条指标的聚合 SQL。
///
/// 把数据集 SQL 模板包成子查询，套上指标的聚合算子 + 列：
/// `SELECT <FN>(<column>) AS value FROM (<dataset.sql_template>) AS bi_ds`。
///
/// 先校验指标合法（[`Metric::validate`]）+ 指标引用的 dataset_key 与传入数据集一致。
pub fn render_metric_sql(dataset: &Dataset, metric: &Metric) -> Result<String, BiEngineError> {
    metric.validate()?;
    if metric.dataset_key != dataset.dataset_key {
        return Err(BiEngineError::DatasetMismatch {
            metric_dataset: metric.dataset_key.clone(),
            dataset_key: dataset.dataset_key.clone(),
        });
    }
    let column = metric.column.trim();
    // column == "*" 仅 COUNT 合法（validate 已拦非 count 的 *），直接用；否则以双引号包标识符。
    let col_expr = if column == "*" {
        "*".to_string()
    } else {
        // 双引号包标识符防关键字冲突（列名是可信本机配置·见模块安全注记）。
        format!("\"{}\"", column.replace('"', "\"\""))
    };
    let sql = format!(
        "SELECT {fn}({col}) AS value FROM ({inner}) AS bi_ds",
        fn = metric.aggregation.sql_fn(),
        col = col_expr,
        inner = dataset.sql_template.trim(),
    );
    Ok(sql)
}

/// 解析一张仪表板卡片对应的指标（从指标集按 metric_key 查找）。
pub fn resolve_card<'a>(
    card: &DashboardCard,
    metrics: &'a [Metric],
) -> Result<&'a Metric, BiEngineError> {
    metrics
        .iter()
        .find(|m| m.metric_key == card.metric_key)
        .ok_or_else(|| BiEngineError::MetricNotFoundForCard(card.metric_key.clone()))
}

/// 解析整张仪表板：先校验仪表板合法，再为每张卡片解析出引用的指标。
///
/// 返回按卡片顺序的 (卡片, 指标) 对。任一卡片引用的指标缺失即整体失败（避免渲染空卡片）。
pub fn resolve_dashboard<'a>(
    dashboard: &'a Dashboard,
    metrics: &'a [Metric],
) -> Result<Vec<(&'a DashboardCard, &'a Metric)>, BiEngineError> {
    dashboard.validate()?;
    let mut out = Vec::with_capacity(dashboard.cards.len());
    for card in &dashboard.cards {
        let metric = resolve_card(card, metrics)?;
        out.push((card, metric));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Aggregation, BiStatus, PrincipalRef};
    use chrono::Utc;

    fn dataset(key: &str, sql: &str) -> Dataset {
        let now = Utc::now();
        Dataset {
            dataset_id: "ds1".into(),
            organization_id: "org-1".into(),
            dataset_key: key.into(),
            name: "测试数据集".into(),
            description: None,
            sql_template: sql.into(),
            status: BiStatus::Active,
            created_by: PrincipalRef::person("admin"),
            created_at: now,
            updated_at: now,
        }
    }

    fn metric(key: &str, dataset_key: &str, agg: Aggregation, column: &str) -> Metric {
        let now = Utc::now();
        Metric {
            metric_id: format!("m-{key}"),
            organization_id: "org-1".into(),
            metric_key: key.into(),
            name: key.into(),
            description: None,
            dataset_key: dataset_key.into(),
            aggregation: agg,
            column: column.into(),
            unit: None,
            status: BiStatus::Active,
            created_by: PrincipalRef::person("admin"),
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn render_count_star() {
        let ds = dataset("approvals", "SELECT * FROM approval.instances WHERE status='pending'");
        let m = metric("pending", "approvals", Aggregation::Count, "*");
        let sql = render_metric_sql(&ds, &m).unwrap();
        assert_eq!(
            sql,
            "SELECT COUNT(*) AS value FROM (SELECT * FROM approval.instances WHERE status='pending') AS bi_ds"
        );
    }

    #[test]
    fn render_sum_column_quotes_identifier() {
        let ds = dataset("expenses", "SELECT amount FROM finance.vouchers");
        let m = metric("total", "expenses", Aggregation::Sum, "amount");
        let sql = render_metric_sql(&ds, &m).unwrap();
        assert_eq!(
            sql,
            "SELECT SUM(\"amount\") AS value FROM (SELECT amount FROM finance.vouchers) AS bi_ds"
        );
    }

    #[test]
    fn render_rejects_dataset_mismatch() {
        let ds = dataset("approvals", "SELECT 1");
        let m = metric("x", "other", Aggregation::Count, "*");
        let err = render_metric_sql(&ds, &m).unwrap_err();
        assert_eq!(
            err,
            BiEngineError::DatasetMismatch {
                metric_dataset: "other".into(),
                dataset_key: "approvals".into(),
            }
        );
    }

    #[test]
    fn render_propagates_metric_validation() {
        let ds = dataset("expenses", "SELECT amount FROM finance.vouchers");
        // SUM(*) 非法 → 模型校验拦下
        let m = metric("bad", "expenses", Aggregation::Sum, "*");
        let err = render_metric_sql(&ds, &m).unwrap_err();
        assert_eq!(err, BiEngineError::Model(ModelError::StarColumnRequiresCount));
    }

    #[test]
    fn resolve_dashboard_maps_cards_to_metrics() {
        let now = Utc::now();
        let dash = Dashboard {
            dashboard_id: "d1".into(),
            organization_id: "org-1".into(),
            dashboard_key: "ops".into(),
            name: "运营看板".into(),
            description: None,
            cards: vec![
                DashboardCard::unit("待审批", "pending", 0, 0),
                DashboardCard::unit("总额", "total", 0, 1),
            ],
            status: BiStatus::Active,
            owner: PrincipalRef::agent("ops-agent"),
            created_at: now,
            updated_at: now,
        };
        let metrics = vec![
            metric("pending", "approvals", Aggregation::Count, "*"),
            metric("total", "expenses", Aggregation::Sum, "amount"),
        ];
        let resolved = resolve_dashboard(&dash, &metrics).unwrap();
        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].0.title, "待审批");
        assert_eq!(resolved[0].1.metric_key, "pending");
        assert_eq!(resolved[1].1.aggregation, Aggregation::Sum);
    }

    #[test]
    fn resolve_dashboard_fails_on_missing_metric() {
        let now = Utc::now();
        let dash = Dashboard {
            dashboard_id: "d1".into(),
            organization_id: "org-1".into(),
            dashboard_key: "ops".into(),
            name: "看板".into(),
            description: None,
            cards: vec![DashboardCard::unit("缺失", "ghost", 0, 0)],
            status: BiStatus::Active,
            owner: PrincipalRef::person("admin"),
            created_at: now,
            updated_at: now,
        };
        let err = resolve_dashboard(&dash, &[]).unwrap_err();
        assert_eq!(err, BiEngineError::MetricNotFoundForCard("ghost".into()));
    }
}
