//! 职位（job）+ 招聘域统一错误 + schema 常量。
//!
//! 职位状态机：draft → open → on_hold → closed（closed 为终态·on_hold↔open 可来回）。
//! 组织号取自 [`InstanceContext`]（实例级常量），不做跨租户 WHERE 过滤。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use office_suite_core::InstanceContext;

/// 招聘专用 PG schema 名（与 hr/office/fapiao/gating/memory 隔离）。
pub const RECRUITING_SCHEMA: &str = "recruiting";

/// 招聘领域统一错误。
#[derive(Debug, Error)]
pub enum RecruitingError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("validation: {0}")]
    Validation(String),
    #[error("invalid {field}: {value}")]
    InvalidEnum {
        field: &'static str,
        value: String,
    },
    #[error("illegal status transition: {from} -> {to}")]
    IllegalTransition { from: String, to: String },
}

/// 职位状态机。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    /// 草稿（未发布）。
    Draft,
    /// 在招。
    Open,
    /// 暂停（保留·暂不收简历）。
    OnHold,
    /// 关闭（终态）。
    Closed,
}

impl JobStatus {
    /// 落库字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Open => "open",
            Self::OnHold => "on_hold",
            Self::Closed => "closed",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Result<Self, RecruitingError> {
        match s {
            "draft" => Ok(Self::Draft),
            "open" => Ok(Self::Open),
            "on_hold" => Ok(Self::OnHold),
            "closed" => Ok(Self::Closed),
            other => Err(RecruitingError::InvalidEnum {
                field: "job_status",
                value: other.to_string(),
            }),
        }
    }

    /// 是否终态。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Closed)
    }

    /// 合法流转：draft→open·open↔on_hold·{draft,open,on_hold}→closed。
    pub fn can_transition_to(&self, to: JobStatus) -> bool {
        use JobStatus::*;
        matches!(
            (self, to),
            (Draft, Open)
                | (Open, OnHold)
                | (OnHold, Open)
                | (Draft, Closed)
                | (Open, Closed)
                | (OnHold, Closed)
        )
    }
}

/// 职位。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub job_id: String,
    pub organization_id: String,
    pub title: String,
    /// 软关联部门（可空·无跨 schema FK）。
    pub department_id: Option<String>,
    pub description: Option<String>,
    pub headcount: i32,
    pub status: JobStatus,
    pub published_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 职位 store。
#[derive(Clone)]
pub struct JobStore {
    pool: PgPool,
    organization_id: String,
}

impl JobStore {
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

    /// 幂等建 job 表。
    pub async fn ensure_schema(&self) -> Result<(), RecruitingError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {RECRUITING_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {RECRUITING_SCHEMA}.job (
                job_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                title TEXT NOT NULL,
                department_id TEXT,
                description TEXT,
                headcount INTEGER NOT NULL DEFAULT 1,
                status TEXT NOT NULL DEFAULT 'draft',
                published_at TIMESTAMPTZ,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_recruiting_job_status
                ON {RECRUITING_SCHEMA}.job (organization_id, status, created_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 发布职位（job.publish）：建职位并置 open + published_at。
    pub async fn publish_job(
        &self,
        title: &str,
        department_id: Option<&str>,
        description: Option<&str>,
        headcount: i32,
    ) -> Result<Job, RecruitingError> {
        if title.trim().is_empty() {
            return Err(RecruitingError::Validation("title must not be empty".into()));
        }
        if headcount < 1 {
            return Err(RecruitingError::Validation("headcount must be >= 1".into()));
        }
        let now = Utc::now();
        let job_id = format!("job-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {RECRUITING_SCHEMA}.job
                (job_id, organization_id, title, department_id, description, headcount,
                 status, published_at, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,'open',$7,$7,$7)"
        ))
        .bind(&job_id)
        .bind(&self.organization_id)
        .bind(title)
        .bind(department_id)
        .bind(description)
        .bind(headcount)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_job(&job_id).await
    }

    /// 读职位。
    pub async fn get_job(&self, job_id: &str) -> Result<Job, RecruitingError> {
        let row: Option<JobRow> = sqlx::query_as(&format!(
            "SELECT job_id, organization_id, title, department_id, description, headcount,
                    status, published_at, created_at, updated_at
             FROM {RECRUITING_SCHEMA}.job
             WHERE job_id = $1 AND organization_id = $2"
        ))
        .bind(job_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| RecruitingError::NotFound(job_id.to_string()))?
            .into_domain()
    }

    /// 列职位（按状态可选过滤·组织内·创建倒序）。
    pub async fn list_jobs(
        &self,
        status: Option<JobStatus>,
        limit: i64,
    ) -> Result<Vec<Job>, RecruitingError> {
        let rows: Vec<JobRow> = match status {
            Some(st) => {
                sqlx::query_as(&format!(
                    "SELECT job_id, organization_id, title, department_id, description, headcount,
                            status, published_at, created_at, updated_at
                     FROM {RECRUITING_SCHEMA}.job
                     WHERE organization_id = $1 AND status = $2
                     ORDER BY created_at DESC LIMIT $3"
                ))
                .bind(&self.organization_id)
                .bind(st.as_str())
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(&format!(
                    "SELECT job_id, organization_id, title, department_id, description, headcount,
                            status, published_at, created_at, updated_at
                     FROM {RECRUITING_SCHEMA}.job
                     WHERE organization_id = $1
                     ORDER BY created_at DESC LIMIT $2"
                ))
                .bind(&self.organization_id)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.into_iter().map(JobRow::into_domain).collect()
    }

    /// 管职位状态（job.manage）：状态机流转（校合法跳变）。
    pub async fn set_job_status(
        &self,
        job_id: &str,
        to: JobStatus,
    ) -> Result<Job, RecruitingError> {
        let job = self.get_job(job_id).await?;
        if !job.status.can_transition_to(to) {
            return Err(RecruitingError::IllegalTransition {
                from: job.status.as_str().to_string(),
                to: to.as_str().to_string(),
            });
        }
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {RECRUITING_SCHEMA}.job
             SET status = $1, updated_at = $2
             WHERE job_id = $3 AND organization_id = $4"
        ))
        .bind(to.as_str())
        .bind(now)
        .bind(job_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_job(job_id).await
    }
}

#[derive(sqlx::FromRow)]
struct JobRow {
    job_id: String,
    organization_id: String,
    title: String,
    department_id: Option<String>,
    description: Option<String>,
    headcount: i32,
    status: String,
    published_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl JobRow {
    fn into_domain(self) -> Result<Job, RecruitingError> {
        Ok(Job {
            job_id: self.job_id,
            organization_id: self.organization_id,
            title: self.title,
            department_id: self.department_id,
            description: self.description,
            headcount: self.headcount,
            status: JobStatus::parse(&self.status)?,
            published_at: self.published_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_status_roundtrip() {
        for s in [
            JobStatus::Draft,
            JobStatus::Open,
            JobStatus::OnHold,
            JobStatus::Closed,
        ] {
            assert_eq!(JobStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(JobStatus::parse("x").is_err());
    }

    #[test]
    fn job_status_machine() {
        use JobStatus::*;
        assert!(Draft.can_transition_to(Open));
        assert!(Open.can_transition_to(OnHold));
        assert!(OnHold.can_transition_to(Open));
        assert!(Open.can_transition_to(Closed));
        assert!(OnHold.can_transition_to(Closed));
        assert!(Draft.can_transition_to(Closed));
        // 非法。
        assert!(!Draft.can_transition_to(OnHold));
        assert!(!Closed.can_transition_to(Open));
        assert!(!Open.can_transition_to(Draft));
        assert!(!Open.can_transition_to(Open));
        // 终态。
        assert!(Closed.is_terminal());
        assert!(!Open.is_terminal());
        assert!(!Draft.is_terminal());
        assert!(!OnHold.is_terminal());
    }
}
