//! 客户档案（customer）。
//!
//! 客户 upsert（按 customer_id 更新·无则建）+ 查询 + 检索（ILIKE display_name / email / phone）。
//! im_principal_id 软关联 IM principal（人和 agent 平等·可空）。
//! 组织号取自 [`InstanceContext`]（实例级常量）。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::ticket::{CustomerServiceError, CUSTOMERSERVICE_SCHEMA};

/// 客户档案。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Customer {
    pub customer_id: String,
    pub organization_id: String,
    pub display_name: String,
    /// 软关联 IM principal（可空·person:uuid / agent:uuid）。
    pub im_principal_id: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    /// 标签（自由文本数组·分群 / 检索用）。
    pub tags: Vec<String>,
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 客户 store。
#[derive(Clone)]
pub struct CustomerStore {
    pool: PgPool,
    organization_id: String,
}

impl CustomerStore {
    /// 用内置 PG 池 + 实例上下文构造。
    pub fn new(pool: PgPool, ctx: &InstanceContext) -> Self {
        Self {
            pool,
            organization_id: ctx.organization_id().to_string(),
        }
    }

    /// 测试 / 无 ctx 场景。
    pub fn with_organization(pool: PgPool, organization_id: impl Into<String>) -> Self {
        Self {
            pool,
            organization_id: organization_id.into(),
        }
    }

    /// 幂等建 customer 表。
    pub async fn ensure_schema(&self) -> Result<(), CustomerServiceError> {
        sqlx::query(&format!(
            "CREATE SCHEMA IF NOT EXISTS {CUSTOMERSERVICE_SCHEMA}"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {CUSTOMERSERVICE_SCHEMA}.customer (
                customer_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                display_name TEXT NOT NULL,
                im_principal_id TEXT,
                email TEXT,
                phone TEXT,
                tags JSONB NOT NULL DEFAULT '[]'::jsonb,
                note TEXT,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_customerservice_customer_org
                ON {CUSTOMERSERVICE_SCHEMA}.customer (organization_id, created_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 客户 upsert（customer.upsert）：有 customer_id 则更新对应行（组织内）·无则新建。
    #[allow(clippy::too_many_arguments)]
    pub async fn upsert(
        &self,
        customer_id: Option<&str>,
        display_name: &str,
        im_principal_id: Option<&str>,
        email: Option<&str>,
        phone: Option<&str>,
        tags: &[String],
        note: Option<&str>,
    ) -> Result<Customer, CustomerServiceError> {
        if display_name.trim().is_empty() {
            return Err(CustomerServiceError::Validation(
                "display_name must not be empty".into(),
            ));
        }
        let tags_json = serde_json::to_value(tags)
            .map_err(|e| CustomerServiceError::Validation(format!("tags: {e}")))?;
        let now = Utc::now();
        match customer_id {
            Some(id) => {
                // 更新（限组织内·校存在）。
                let _ = self.get_customer(id).await?;
                sqlx::query(&format!(
                    "UPDATE {CUSTOMERSERVICE_SCHEMA}.customer
                     SET display_name = $1, im_principal_id = $2, email = $3, phone = $4,
                         tags = $5, note = $6, updated_at = $7
                     WHERE customer_id = $8 AND organization_id = $9"
                ))
                .bind(display_name)
                .bind(im_principal_id)
                .bind(email)
                .bind(phone)
                .bind(&tags_json)
                .bind(note)
                .bind(now)
                .bind(id)
                .bind(&self.organization_id)
                .execute(&self.pool)
                .await?;
                self.get_customer(id).await
            }
            None => {
                let new_id = format!("cust-{}", Uuid::new_v4());
                sqlx::query(&format!(
                    "INSERT INTO {CUSTOMERSERVICE_SCHEMA}.customer
                        (customer_id, organization_id, display_name, im_principal_id, email, phone,
                         tags, note, created_at, updated_at)
                     VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$9)"
                ))
                .bind(&new_id)
                .bind(&self.organization_id)
                .bind(display_name)
                .bind(im_principal_id)
                .bind(email)
                .bind(phone)
                .bind(&tags_json)
                .bind(note)
                .bind(now)
                .execute(&self.pool)
                .await?;
                self.get_customer(&new_id).await
            }
        }
    }

    /// 读客户。
    pub async fn get_customer(&self, customer_id: &str) -> Result<Customer, CustomerServiceError> {
        let row: Option<CustomerRow> = sqlx::query_as(&format!(
            "SELECT customer_id, organization_id, display_name, im_principal_id, email, phone,
                    tags, note, created_at, updated_at
             FROM {CUSTOMERSERVICE_SCHEMA}.customer
             WHERE customer_id = $1 AND organization_id = $2"
        ))
        .bind(customer_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| CustomerServiceError::NotFound(customer_id.to_string()))?
            .into_domain()
    }

    /// 检索客户（customer.query·按关键词 ILIKE display_name/email/phone·空关键词列全部）。
    pub async fn query(
        &self,
        keyword: Option<&str>,
        limit: i64,
    ) -> Result<Vec<Customer>, CustomerServiceError> {
        let rows: Vec<CustomerRow> = match keyword.filter(|k| !k.trim().is_empty()) {
            Some(k) => {
                let pat = format!("%{k}%");
                sqlx::query_as(&format!(
                    "SELECT customer_id, organization_id, display_name, im_principal_id, email, phone,
                            tags, note, created_at, updated_at
                     FROM {CUSTOMERSERVICE_SCHEMA}.customer
                     WHERE organization_id = $1
                       AND (display_name ILIKE $2 OR email ILIKE $2 OR phone ILIKE $2)
                     ORDER BY created_at DESC LIMIT $3"
                ))
                .bind(&self.organization_id)
                .bind(&pat)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(&format!(
                    "SELECT customer_id, organization_id, display_name, im_principal_id, email, phone,
                            tags, note, created_at, updated_at
                     FROM {CUSTOMERSERVICE_SCHEMA}.customer
                     WHERE organization_id = $1
                     ORDER BY created_at DESC LIMIT $2"
                ))
                .bind(&self.organization_id)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.into_iter().map(CustomerRow::into_domain).collect()
    }
}

#[derive(sqlx::FromRow)]
struct CustomerRow {
    customer_id: String,
    organization_id: String,
    display_name: String,
    im_principal_id: Option<String>,
    email: Option<String>,
    phone: Option<String>,
    tags: serde_json::Value,
    note: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl CustomerRow {
    fn into_domain(self) -> Result<Customer, CustomerServiceError> {
        let tags: Vec<String> = serde_json::from_value(self.tags).unwrap_or_default();
        Ok(Customer {
            customer_id: self.customer_id,
            organization_id: self.organization_id,
            display_name: self.display_name,
            im_principal_id: self.im_principal_id,
            email: self.email,
            phone: self.phone,
            tags,
            note: self.note,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}
