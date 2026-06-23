//! CSAT 满意度（csat）。
//!
//! 记录一条工单满意度评分（1-5）+ 可选评论·关联工单。组织号取自 [`InstanceContext`]。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::ticket::{CustomerServiceError, CUSTOMERSERVICE_SCHEMA};

/// CSAT 满意度记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Csat {
    pub csat_id: String,
    pub organization_id: String,
    pub ticket_id: String,
    /// 1-5 分。
    pub score: i32,
    pub comment: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// CSAT store。
#[derive(Clone)]
pub struct CsatStore {
    pool: PgPool,
    organization_id: String,
}

impl CsatStore {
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

    /// 幂等建 csat 表（依赖 ticket 表已存）。
    pub async fn ensure_schema(&self) -> Result<(), CustomerServiceError> {
        sqlx::query(&format!(
            "CREATE SCHEMA IF NOT EXISTS {CUSTOMERSERVICE_SCHEMA}"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {CUSTOMERSERVICE_SCHEMA}.csat (
                csat_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                ticket_id TEXT NOT NULL REFERENCES {CUSTOMERSERVICE_SCHEMA}.ticket(ticket_id) ON DELETE CASCADE,
                score INTEGER NOT NULL,
                comment TEXT,
                created_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_customerservice_csat_ticket
                ON {CUSTOMERSERVICE_SCHEMA}.csat (organization_id, ticket_id)"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 记录满意度（csat.record）：score 必须 1-5。
    pub async fn record(
        &self,
        ticket_id: &str,
        score: i32,
        comment: Option<&str>,
    ) -> Result<Csat, CustomerServiceError> {
        if !(1..=5).contains(&score) {
            return Err(CustomerServiceError::Validation(format!(
                "score must be 1-5, got {score}"
            )));
        }
        if ticket_id.trim().is_empty() {
            return Err(CustomerServiceError::Validation(
                "ticket_id must not be empty".into(),
            ));
        }
        let now = Utc::now();
        let csat_id = format!("csat-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {CUSTOMERSERVICE_SCHEMA}.csat
                (csat_id, organization_id, ticket_id, score, comment, created_at)
             VALUES ($1,$2,$3,$4,$5,$6)"
        ))
        .bind(&csat_id)
        .bind(&self.organization_id)
        .bind(ticket_id)
        .bind(score)
        .bind(comment)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(Csat {
            csat_id,
            organization_id: self.organization_id.clone(),
            ticket_id: ticket_id.to_string(),
            score,
            comment: comment.map(ToOwned::to_owned),
            created_at: now,
        })
    }
}

#[cfg(test)]
mod tests {
    // score 范围校验是纯逻辑·但 record 需 DB·此处仅留范围常量自检（边界）。
    #[test]
    fn score_range_bounds() {
        assert!((1..=5).contains(&1));
        assert!((1..=5).contains(&5));
        assert!(!(1..=5).contains(&0));
        assert!(!(1..=5).contains(&6));
    }
}
