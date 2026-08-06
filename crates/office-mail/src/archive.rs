//! 办公邮件本地档案（元数据·不存正文·BP-B1）。
//! schema `office_mail`：outbound_archive。

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use office_suite_core::InstanceContext;

pub const MAIL_ARCHIVE_SCHEMA: &str = "office_mail";

#[derive(Debug, Error)]
pub enum MailArchiveError {
    #[error("database: {0}")]
    Db(#[from] sqlx::Error),
    #[error("not found: {0}")]
    NotFound(String),
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OutboundArchiveEntry {
    pub message_id: String,
    pub organization_id: String,
    pub to_addr: String,
    pub template_id: String,
    pub idempotency_key: String,
    pub object_id: Option<String>,
    pub status: String,
    pub delivery: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone)]
pub struct MailArchiveStore {
    pool: PgPool,
    organization_id: String,
}

impl MailArchiveStore {
    pub fn new(pool: PgPool, ctx: &InstanceContext) -> Self {
        Self {
            pool,
            organization_id: ctx.organization_id().to_string(),
        }
    }

    pub async fn ensure_schema(&self) -> Result<(), MailArchiveError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {MAIL_ARCHIVE_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {MAIL_ARCHIVE_SCHEMA}.outbound_archive (
                message_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                to_addr TEXT NOT NULL,
                template_id TEXT NOT NULL,
                idempotency_key TEXT NOT NULL,
                object_id TEXT,
                status TEXT NOT NULL,
                delivery TEXT NOT NULL DEFAULT 'local',
                created_at TIMESTAMPTZ NOT NULL,
                UNIQUE (organization_id, idempotency_key)
            )"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn record_outbound(
        &self,
        to_addr: &str,
        template_id: &str,
        idempotency_key: &str,
        object_id: Option<&str>,
        status: &str,
        delivery: &str,
        message_id: Option<String>,
    ) -> Result<OutboundArchiveEntry, MailArchiveError> {
        let now = Utc::now();
        let message_id =
            message_id.unwrap_or_else(|| format!("mail_local_{}", Uuid::new_v4()));
        // 幂等：同 key 已存在则返回已有
        let existing: Option<(String,)> = sqlx::query_as(&format!(
            "SELECT message_id FROM {MAIL_ARCHIVE_SCHEMA}.outbound_archive
             WHERE organization_id = $1 AND idempotency_key = $2"
        ))
        .bind(&self.organization_id)
        .bind(idempotency_key)
        .fetch_optional(&self.pool)
        .await?;
        if let Some((mid,)) = existing {
            return self.get_status(&mid).await;
        }
        sqlx::query(&format!(
            "INSERT INTO {MAIL_ARCHIVE_SCHEMA}.outbound_archive
                (message_id, organization_id, to_addr, template_id, idempotency_key,
                 object_id, status, delivery, created_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)"
        ))
        .bind(&message_id)
        .bind(&self.organization_id)
        .bind(to_addr)
        .bind(template_id)
        .bind(idempotency_key)
        .bind(object_id)
        .bind(status)
        .bind(delivery)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(OutboundArchiveEntry {
            message_id,
            organization_id: self.organization_id.clone(),
            to_addr: to_addr.to_string(),
            template_id: template_id.to_string(),
            idempotency_key: idempotency_key.to_string(),
            object_id: object_id.map(str::to_string),
            status: status.to_string(),
            delivery: delivery.to_string(),
            created_at: now,
        })
    }

    pub async fn get_status(&self, message_id: &str) -> Result<OutboundArchiveEntry, MailArchiveError> {
        let row: Option<(
            String,
            String,
            String,
            String,
            String,
            Option<String>,
            String,
            String,
            DateTime<Utc>,
        )> = sqlx::query_as(&format!(
            "SELECT message_id, organization_id, to_addr, template_id, idempotency_key,
                    object_id, status, delivery, created_at
             FROM {MAIL_ARCHIVE_SCHEMA}.outbound_archive
             WHERE message_id = $1 AND organization_id = $2"
        ))
        .bind(message_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        let r = row.ok_or_else(|| MailArchiveError::NotFound(message_id.to_string()))?;
        Ok(OutboundArchiveEntry {
            message_id: r.0,
            organization_id: r.1,
            to_addr: r.2,
            template_id: r.3,
            idempotency_key: r.4,
            object_id: r.5,
            status: r.6,
            delivery: r.7,
            created_at: r.8,
        })
    }

    pub async fn list_recent(&self, limit: i64) -> Result<Vec<OutboundArchiveEntry>, MailArchiveError> {
        let rows: Vec<(
            String,
            String,
            String,
            String,
            String,
            Option<String>,
            String,
            String,
            DateTime<Utc>,
        )> = sqlx::query_as(&format!(
            "SELECT message_id, organization_id, to_addr, template_id, idempotency_key,
                    object_id, status, delivery, created_at
             FROM {MAIL_ARCHIVE_SCHEMA}.outbound_archive
             WHERE organization_id = $1
             ORDER BY created_at DESC LIMIT $2"
        ))
        .bind(&self.organization_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| OutboundArchiveEntry {
                message_id: r.0,
                organization_id: r.1,
                to_addr: r.2,
                template_id: r.3,
                idempotency_key: r.4,
                object_id: r.5,
                status: r.6,
                delivery: r.7,
                created_at: r.8,
            })
            .collect())
    }
}
