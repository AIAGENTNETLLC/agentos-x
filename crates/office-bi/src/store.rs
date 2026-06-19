//! 内置 PG `bi` schema 持久化（数据集 / 指标 / 仪表板 / 公告 CRUD）。
//!
//! 全部用 `sqlx::query` / `sqlx::query_as` 运行时检查，**禁 `query!` 编译期宏**
//! （对齐 office-approval / pg_embedded 风格·`cargo build` 不依赖 DB 连接）。
//!
//! 落库前先跑模型 / 引擎纯校验（[`crate::model`] / [`crate::engine`]），把不合法配置拦在写库前。

use chrono::Utc;
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::engine::BiEngineError;
use crate::model::{
    Aggregation, Announcement, BiStatus, Dashboard, DashboardCard, Dataset, Metric, ModelError,
    PrincipalRef,
};

/// BI 库专用 PG schema 名（与 office/approval/hr/finance/memory 隔离）。
pub const BI_SCHEMA: &str = "bi";

/// BI 库错误。
#[derive(Debug, Error)]
pub enum BiStoreError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("model error: {0}")]
    Model(#[from] ModelError),
    #[error("engine error: {0}")]
    Engine(#[from] BiEngineError),
    #[error("validation: {0}")]
    Validation(String),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
}

/// BI 库 store（持有内置 PG 池 + 实例上下文·单租户组织号常量）。
#[derive(Clone)]
pub struct BiStore {
    pool: PgPool,
    organization_id: String,
}

impl BiStore {
    /// 用现成内置 PG 池 + 实例上下文构造（单租户·组织号取自 InstanceContext）。
    pub fn new(pool: PgPool, ctx: &InstanceContext) -> Self {
        Self {
            pool,
            organization_id: ctx.organization_id().to_string(),
        }
    }

    /// 用现成池 + 显式组织号构造（测试 / 无 ctx 场景）。
    pub fn with_organization(pool: PgPool, organization_id: impl Into<String>) -> Self {
        Self {
            pool,
            organization_id: organization_id.into(),
        }
    }

    /// 幂等建 bi schema + 表（与 migrations/0001 一致·首启自建·空库零数据）。
    pub async fn ensure_schema(&self) -> Result<(), BiStoreError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {BI_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        // 数据集定义（只读 SQL 模板）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {BI_SCHEMA}.datasets (
                dataset_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                dataset_key TEXT NOT NULL,
                name TEXT NOT NULL,
                description TEXT,
                sql_template TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'active',
                created_by_principal_id TEXT NOT NULL,
                created_by_principal_type TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (organization_id, dataset_key)
            )"
        ))
        .execute(&self.pool)
        .await?;
        // 指标定义（聚合·指向数据集列）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {BI_SCHEMA}.metrics (
                metric_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                metric_key TEXT NOT NULL,
                name TEXT NOT NULL,
                description TEXT,
                dataset_key TEXT NOT NULL,
                aggregation TEXT NOT NULL,
                column_name TEXT NOT NULL,
                unit TEXT,
                status TEXT NOT NULL DEFAULT 'active',
                created_by_principal_id TEXT NOT NULL,
                created_by_principal_type TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (organization_id, metric_key)
            )"
        ))
        .execute(&self.pool)
        .await?;
        // 仪表板（cards 存 Vec<DashboardCard> JSON）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {BI_SCHEMA}.dashboards (
                dashboard_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                dashboard_key TEXT NOT NULL,
                name TEXT NOT NULL,
                description TEXT,
                cards JSONB NOT NULL DEFAULT '[]'::jsonb,
                status TEXT NOT NULL DEFAULT 'active',
                owner_principal_id TEXT NOT NULL,
                owner_principal_type TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (organization_id, dashboard_key)
            )"
        ))
        .execute(&self.pool)
        .await?;
        // 公告（重塑 EOS 0021·删 read_count / reads 明细）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {BI_SCHEMA}.announcements (
                announcement_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                title TEXT NOT NULL,
                body TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'active',
                published_by_principal_id TEXT NOT NULL,
                published_by_principal_type TEXT NOT NULL,
                published_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_{BI_SCHEMA}_announcements_org_published
             ON {BI_SCHEMA}.announcements (organization_id, published_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // ---------------- 数据集 ----------------

    /// 创建数据集（dataset_key 同实例内唯一）。
    pub async fn create_dataset(
        &self,
        dataset_key: &str,
        name: &str,
        description: Option<String>,
        sql_template: &str,
        created_by: &PrincipalRef,
    ) -> Result<Dataset, BiStoreError> {
        if dataset_key.trim().is_empty() {
            return Err(BiStoreError::Validation("dataset_key must not be empty".into()));
        }
        if sql_template.trim().is_empty() {
            return Err(BiStoreError::Validation("sql_template must not be empty".into()));
        }
        let now = Utc::now();
        let dataset_id = format!("ds-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {BI_SCHEMA}.datasets
                (dataset_id, organization_id, dataset_key, name, description, sql_template,
                 status, created_by_principal_id, created_by_principal_type, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,'active',$7,$8,$9,$9)"
        ))
        .bind(&dataset_id)
        .bind(&self.organization_id)
        .bind(dataset_key)
        .bind(name)
        .bind(&description)
        .bind(sql_template)
        .bind(&created_by.principal_id)
        .bind(&created_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(Dataset {
            dataset_id,
            organization_id: self.organization_id.clone(),
            dataset_key: dataset_key.to_string(),
            name: name.to_string(),
            description,
            sql_template: sql_template.to_string(),
            status: BiStatus::Active,
            created_by: created_by.clone(),
            created_at: now,
            updated_at: now,
        })
    }

    /// 按 dataset_key 取数据集。
    pub async fn get_dataset(&self, dataset_key: &str) -> Result<Dataset, BiStoreError> {
        let row: Option<DatasetRow> = sqlx::query_as(&format!(
            "SELECT dataset_id, organization_id, dataset_key, name, description, sql_template,
                    status, created_by_principal_id, created_by_principal_type, created_at, updated_at
             FROM {BI_SCHEMA}.datasets
             WHERE organization_id = $1 AND dataset_key = $2"
        ))
        .bind(&self.organization_id)
        .bind(dataset_key)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| BiStoreError::NotFound(dataset_key.to_string()))?
            .into_domain()
    }

    /// 列数据集（组织内·按 created_at 倒序）。
    pub async fn list_datasets(&self) -> Result<Vec<Dataset>, BiStoreError> {
        let rows: Vec<DatasetRow> = sqlx::query_as(&format!(
            "SELECT dataset_id, organization_id, dataset_key, name, description, sql_template,
                    status, created_by_principal_id, created_by_principal_type, created_at, updated_at
             FROM {BI_SCHEMA}.datasets
             WHERE organization_id = $1
             ORDER BY created_at DESC"
        ))
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(DatasetRow::into_domain).collect()
    }

    // ---------------- 指标 ----------------

    /// 创建指标（metric_key 同实例内唯一·落库前跑 [`Metric::validate`]）。
    #[allow(clippy::too_many_arguments)]
    pub async fn create_metric(
        &self,
        metric_key: &str,
        name: &str,
        description: Option<String>,
        dataset_key: &str,
        aggregation: Aggregation,
        column: &str,
        unit: Option<String>,
        created_by: &PrincipalRef,
    ) -> Result<Metric, BiStoreError> {
        let now = Utc::now();
        let metric = Metric {
            metric_id: format!("metric-{}", Uuid::new_v4()),
            organization_id: self.organization_id.clone(),
            metric_key: metric_key.to_string(),
            name: name.to_string(),
            description,
            dataset_key: dataset_key.to_string(),
            aggregation,
            column: column.to_string(),
            unit,
            status: BiStatus::Active,
            created_by: created_by.clone(),
            created_at: now,
            updated_at: now,
        };
        metric.validate()?;
        sqlx::query(&format!(
            "INSERT INTO {BI_SCHEMA}.metrics
                (metric_id, organization_id, metric_key, name, description, dataset_key,
                 aggregation, column_name, unit, status,
                 created_by_principal_id, created_by_principal_type, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,'active',$10,$11,$12,$12)"
        ))
        .bind(&metric.metric_id)
        .bind(&self.organization_id)
        .bind(&metric.metric_key)
        .bind(&metric.name)
        .bind(&metric.description)
        .bind(&metric.dataset_key)
        .bind(metric.aggregation.as_str())
        .bind(&metric.column)
        .bind(&metric.unit)
        .bind(&created_by.principal_id)
        .bind(&created_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(metric)
    }

    /// 按 metric_key 取指标。
    pub async fn get_metric(&self, metric_key: &str) -> Result<Metric, BiStoreError> {
        let row: Option<MetricRow> = sqlx::query_as(&format!(
            "SELECT metric_id, organization_id, metric_key, name, description, dataset_key,
                    aggregation, column_name, unit, status,
                    created_by_principal_id, created_by_principal_type, created_at, updated_at
             FROM {BI_SCHEMA}.metrics
             WHERE organization_id = $1 AND metric_key = $2"
        ))
        .bind(&self.organization_id)
        .bind(metric_key)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| BiStoreError::NotFound(metric_key.to_string()))?
            .into_domain()
    }

    /// 列指标（组织内·按 created_at 倒序）。
    pub async fn list_metrics(&self) -> Result<Vec<Metric>, BiStoreError> {
        let rows: Vec<MetricRow> = sqlx::query_as(&format!(
            "SELECT metric_id, organization_id, metric_key, name, description, dataset_key,
                    aggregation, column_name, unit, status,
                    created_by_principal_id, created_by_principal_type, created_at, updated_at
             FROM {BI_SCHEMA}.metrics
             WHERE organization_id = $1
             ORDER BY created_at DESC"
        ))
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(MetricRow::into_domain).collect()
    }

    // ---------------- 仪表板 ----------------

    /// 创建仪表板（dashboard_key 同实例内唯一·落库前跑 [`Dashboard::validate`]）。
    pub async fn create_dashboard(
        &self,
        dashboard_key: &str,
        name: &str,
        description: Option<String>,
        cards: Vec<DashboardCard>,
        owner: &PrincipalRef,
    ) -> Result<Dashboard, BiStoreError> {
        let now = Utc::now();
        let dashboard = Dashboard {
            dashboard_id: format!("dash-{}", Uuid::new_v4()),
            organization_id: self.organization_id.clone(),
            dashboard_key: dashboard_key.to_string(),
            name: name.to_string(),
            description,
            cards,
            status: BiStatus::Active,
            owner: owner.clone(),
            created_at: now,
            updated_at: now,
        };
        dashboard.validate()?;
        let cards_json = serde_json::to_value(&dashboard.cards)?;
        sqlx::query(&format!(
            "INSERT INTO {BI_SCHEMA}.dashboards
                (dashboard_id, organization_id, dashboard_key, name, description, cards,
                 status, owner_principal_id, owner_principal_type, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,'active',$7,$8,$9,$9)"
        ))
        .bind(&dashboard.dashboard_id)
        .bind(&self.organization_id)
        .bind(&dashboard.dashboard_key)
        .bind(&dashboard.name)
        .bind(&dashboard.description)
        .bind(&cards_json)
        .bind(&owner.principal_id)
        .bind(&owner.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(dashboard)
    }

    /// 按 dashboard_key 取仪表板。
    pub async fn get_dashboard(&self, dashboard_key: &str) -> Result<Dashboard, BiStoreError> {
        let row: Option<DashboardRow> = sqlx::query_as(&format!(
            "SELECT dashboard_id, organization_id, dashboard_key, name, description, cards,
                    status, owner_principal_id, owner_principal_type, created_at, updated_at
             FROM {BI_SCHEMA}.dashboards
             WHERE organization_id = $1 AND dashboard_key = $2"
        ))
        .bind(&self.organization_id)
        .bind(dashboard_key)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| BiStoreError::NotFound(dashboard_key.to_string()))?
            .into_domain()
    }

    /// 列仪表板（组织内·按 created_at 倒序）。
    pub async fn list_dashboards(&self) -> Result<Vec<Dashboard>, BiStoreError> {
        let rows: Vec<DashboardRow> = sqlx::query_as(&format!(
            "SELECT dashboard_id, organization_id, dashboard_key, name, description, cards,
                    status, owner_principal_id, owner_principal_type, created_at, updated_at
             FROM {BI_SCHEMA}.dashboards
             WHERE organization_id = $1
             ORDER BY created_at DESC"
        ))
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(DashboardRow::into_domain).collect()
    }

    // ---------------- 公告 ----------------

    /// 发布公告（status=active 表已发布）。
    pub async fn publish_announcement(
        &self,
        title: &str,
        body: &str,
        published_by: &PrincipalRef,
    ) -> Result<Announcement, BiStoreError> {
        if title.trim().is_empty() {
            return Err(BiStoreError::Validation("title must not be empty".into()));
        }
        let now = Utc::now();
        let announcement_id = format!("ann-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {BI_SCHEMA}.announcements
                (announcement_id, organization_id, title, body, status,
                 published_by_principal_id, published_by_principal_type, published_at, updated_at)
             VALUES ($1,$2,$3,$4,'active',$5,$6,$7,$7)"
        ))
        .bind(&announcement_id)
        .bind(&self.organization_id)
        .bind(title)
        .bind(body)
        .bind(&published_by.principal_id)
        .bind(&published_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(Announcement {
            announcement_id,
            organization_id: self.organization_id.clone(),
            title: title.to_string(),
            body: body.to_string(),
            status: BiStatus::Active,
            published_by: published_by.clone(),
            published_at: now,
            updated_at: now,
        })
    }

    /// 归档公告（撤下·status=archived）。
    pub async fn archive_announcement(&self, announcement_id: &str) -> Result<(), BiStoreError> {
        let now = Utc::now();
        let affected = sqlx::query(&format!(
            "UPDATE {BI_SCHEMA}.announcements
             SET status = 'archived', updated_at = $1
             WHERE announcement_id = $2 AND organization_id = $3"
        ))
        .bind(now)
        .bind(announcement_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if affected == 0 {
            return Err(BiStoreError::NotFound(announcement_id.to_string()));
        }
        Ok(())
    }

    /// 列公告（组织内·按发布时间倒序·only_active 只看已发布）。
    pub async fn list_announcements(
        &self,
        only_active: bool,
        limit: i64,
    ) -> Result<Vec<Announcement>, BiStoreError> {
        let rows: Vec<AnnouncementRow> = if only_active {
            sqlx::query_as(&format!(
                "SELECT announcement_id, organization_id, title, body, status,
                        published_by_principal_id, published_by_principal_type, published_at, updated_at
                 FROM {BI_SCHEMA}.announcements
                 WHERE organization_id = $1 AND status = 'active'
                 ORDER BY published_at DESC LIMIT $2"
            ))
            .bind(&self.organization_id)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query_as(&format!(
                "SELECT announcement_id, organization_id, title, body, status,
                        published_by_principal_id, published_by_principal_type, published_at, updated_at
                 FROM {BI_SCHEMA}.announcements
                 WHERE organization_id = $1
                 ORDER BY published_at DESC LIMIT $2"
            ))
            .bind(&self.organization_id)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?
        };
        rows.into_iter().map(AnnouncementRow::into_domain).collect()
    }
}

// ---------------- sqlx 行映射 ----------------

#[derive(sqlx::FromRow)]
struct DatasetRow {
    dataset_id: String,
    organization_id: String,
    dataset_key: String,
    name: String,
    description: Option<String>,
    sql_template: String,
    status: String,
    created_by_principal_id: String,
    created_by_principal_type: String,
    created_at: chrono::DateTime<Utc>,
    updated_at: chrono::DateTime<Utc>,
}

impl DatasetRow {
    fn into_domain(self) -> Result<Dataset, BiStoreError> {
        Ok(Dataset {
            dataset_id: self.dataset_id,
            organization_id: self.organization_id,
            dataset_key: self.dataset_key,
            name: self.name,
            description: self.description,
            sql_template: self.sql_template,
            status: BiStatus::parse(&self.status)?,
            created_by: PrincipalRef::new(
                self.created_by_principal_id,
                self.created_by_principal_type,
            ),
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct MetricRow {
    metric_id: String,
    organization_id: String,
    metric_key: String,
    name: String,
    description: Option<String>,
    dataset_key: String,
    aggregation: String,
    column_name: String,
    unit: Option<String>,
    status: String,
    created_by_principal_id: String,
    created_by_principal_type: String,
    created_at: chrono::DateTime<Utc>,
    updated_at: chrono::DateTime<Utc>,
}

impl MetricRow {
    fn into_domain(self) -> Result<Metric, BiStoreError> {
        Ok(Metric {
            metric_id: self.metric_id,
            organization_id: self.organization_id,
            metric_key: self.metric_key,
            name: self.name,
            description: self.description,
            dataset_key: self.dataset_key,
            aggregation: Aggregation::parse(&self.aggregation)?,
            column: self.column_name,
            unit: self.unit,
            status: BiStatus::parse(&self.status)?,
            created_by: PrincipalRef::new(
                self.created_by_principal_id,
                self.created_by_principal_type,
            ),
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct DashboardRow {
    dashboard_id: String,
    organization_id: String,
    dashboard_key: String,
    name: String,
    description: Option<String>,
    cards: serde_json::Value,
    status: String,
    owner_principal_id: String,
    owner_principal_type: String,
    created_at: chrono::DateTime<Utc>,
    updated_at: chrono::DateTime<Utc>,
}

impl DashboardRow {
    fn into_domain(self) -> Result<Dashboard, BiStoreError> {
        let cards: Vec<DashboardCard> = serde_json::from_value(self.cards)?;
        Ok(Dashboard {
            dashboard_id: self.dashboard_id,
            organization_id: self.organization_id,
            dashboard_key: self.dashboard_key,
            name: self.name,
            description: self.description,
            cards,
            status: BiStatus::parse(&self.status)?,
            owner: PrincipalRef::new(self.owner_principal_id, self.owner_principal_type),
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct AnnouncementRow {
    announcement_id: String,
    organization_id: String,
    title: String,
    body: String,
    status: String,
    published_by_principal_id: String,
    published_by_principal_type: String,
    published_at: chrono::DateTime<Utc>,
    updated_at: chrono::DateTime<Utc>,
}

impl AnnouncementRow {
    fn into_domain(self) -> Result<Announcement, BiStoreError> {
        Ok(Announcement {
            announcement_id: self.announcement_id,
            organization_id: self.organization_id,
            title: self.title,
            body: self.body,
            status: BiStatus::parse(&self.status)?,
            published_by: PrincipalRef::new(
                self.published_by_principal_id,
                self.published_by_principal_type,
            ),
            published_at: self.published_at,
            updated_at: self.updated_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::postgres::PgPoolOptions;

    /// 集成测试：BI_DATABASE_URL 未设时 graceful skip（宇 Linux 真测·不标 ignore）。
    #[tokio::test]
    async fn integration_full_flow() {
        let url = match std::env::var("BI_DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_full_flow] BI_DATABASE_URL not set — skipping");
                return;
            }
        };
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .expect("connect");
        let store = BiStore::with_organization(pool, "org-test");
        store.ensure_schema().await.expect("ensure_schema");
        store.ensure_schema().await.expect("idempotent");

        let admin = PrincipalRef::person("admin");
        store
            .create_dataset(
                "approvals",
                "待审批数据集",
                None,
                "SELECT * FROM approval.instances WHERE status='pending'",
                &admin,
            )
            .await
            .expect("create_dataset");
        store
            .create_metric(
                "pending_approvals",
                "待审批数",
                None,
                "approvals",
                Aggregation::Count,
                "*",
                Some("单".into()),
                &admin,
            )
            .await
            .expect("create_metric");
        store
            .create_dashboard(
                "ops",
                "运营看板",
                None,
                vec![DashboardCard::unit("待审批", "pending_approvals", 0, 0)],
                &admin,
            )
            .await
            .expect("create_dashboard");
        let ann = store
            .publish_announcement("系统升级", "本周六维护", &admin)
            .await
            .expect("publish");

        assert_eq!(store.list_datasets().await.unwrap().len(), 1);
        assert_eq!(store.list_metrics().await.unwrap().len(), 1);
        assert_eq!(store.list_dashboards().await.unwrap().len(), 1);
        assert_eq!(store.list_announcements(true, 50).await.unwrap().len(), 1);

        store.archive_announcement(&ann.announcement_id).await.expect("archive");
        assert_eq!(store.list_announcements(true, 50).await.unwrap().len(), 0);
        assert_eq!(store.list_announcements(false, 50).await.unwrap().len(), 1);
    }
}
