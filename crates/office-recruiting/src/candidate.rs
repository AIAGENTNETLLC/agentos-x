//! 候选人（candidate）。
//!
//! 候选人阶段状态机：applied → screening → interview → offer → hired（顺序推进）；
//! 任意非终态 → rejected（淘汰）。hired / rejected 为终态。
//! 组织号取自 [`InstanceContext`]（实例级常量）。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::job::{RecruitingError, RECRUITING_SCHEMA};

/// 候选人阶段状态机。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateStage {
    /// 已投递。
    Applied,
    /// 筛选中。
    Screening,
    /// 面试中。
    Interview,
    /// offer 阶段。
    Offer,
    /// 已录用（终态）。
    Hired,
    /// 已淘汰（终态）。
    Rejected,
}

impl CandidateStage {
    /// 落库字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Screening => "screening",
            Self::Interview => "interview",
            Self::Offer => "offer",
            Self::Hired => "hired",
            Self::Rejected => "rejected",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Result<Self, RecruitingError> {
        match s {
            "applied" => Ok(Self::Applied),
            "screening" => Ok(Self::Screening),
            "interview" => Ok(Self::Interview),
            "offer" => Ok(Self::Offer),
            "hired" => Ok(Self::Hired),
            "rejected" => Ok(Self::Rejected),
            other => Err(RecruitingError::InvalidEnum {
                field: "candidate_stage",
                value: other.to_string(),
            }),
        }
    }

    /// 是否终态。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Hired | Self::Rejected)
    }

    /// 合法流转：顺序推进 applied→screening→interview→offer→hired；任意非终态→rejected。
    pub fn can_transition_to(&self, to: CandidateStage) -> bool {
        use CandidateStage::*;
        if self.is_terminal() {
            return false;
        }
        // 任意非终态都可被淘汰。
        if to == Rejected {
            return true;
        }
        matches!(
            (self, to),
            (Applied, Screening)
                | (Screening, Interview)
                | (Interview, Offer)
                | (Offer, Hired)
        )
    }
}

/// 候选人。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    pub candidate_id: String,
    pub organization_id: String,
    pub job_id: String,
    pub name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    /// 简历附件指针（外部库 doc_ref）。
    pub resume_ref: Option<String>,
    pub source: Option<String>,
    pub stage: CandidateStage,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 候选人 store。
#[derive(Clone)]
pub struct CandidateStore {
    pool: PgPool,
    organization_id: String,
}

impl CandidateStore {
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

    /// 幂等建 candidate 表（依赖 job 表已存·publish_job 路径或 ensure 顺序保证）。
    pub async fn ensure_schema(&self) -> Result<(), RecruitingError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {RECRUITING_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {RECRUITING_SCHEMA}.candidate (
                candidate_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                job_id TEXT NOT NULL REFERENCES {RECRUITING_SCHEMA}.job(job_id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                email TEXT,
                phone TEXT,
                resume_ref TEXT,
                source TEXT,
                stage TEXT NOT NULL DEFAULT 'applied',
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_recruiting_candidate_job
                ON {RECRUITING_SCHEMA}.candidate (organization_id, job_id, stage, created_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 候选人投递（candidate.apply）：建候选人·stage 起 applied。
    pub async fn apply(
        &self,
        job_id: &str,
        name: &str,
        email: Option<&str>,
        phone: Option<&str>,
        resume_ref: Option<&str>,
        source: Option<&str>,
    ) -> Result<Candidate, RecruitingError> {
        if name.trim().is_empty() {
            return Err(RecruitingError::Validation("name must not be empty".into()));
        }
        if job_id.trim().is_empty() {
            return Err(RecruitingError::Validation("job_id must not be empty".into()));
        }
        let now = Utc::now();
        let candidate_id = format!("cand-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {RECRUITING_SCHEMA}.candidate
                (candidate_id, organization_id, job_id, name, email, phone, resume_ref,
                 source, stage, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,'applied',$9,$9)"
        ))
        .bind(&candidate_id)
        .bind(&self.organization_id)
        .bind(job_id)
        .bind(name)
        .bind(email)
        .bind(phone)
        .bind(resume_ref)
        .bind(source)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_candidate(&candidate_id).await
    }

    /// 读候选人。
    pub async fn get_candidate(&self, candidate_id: &str) -> Result<Candidate, RecruitingError> {
        let row: Option<CandidateRow> = sqlx::query_as(&format!(
            "SELECT candidate_id, organization_id, job_id, name, email, phone, resume_ref,
                    source, stage, created_at, updated_at
             FROM {RECRUITING_SCHEMA}.candidate
             WHERE candidate_id = $1 AND organization_id = $2"
        ))
        .bind(candidate_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| RecruitingError::NotFound(candidate_id.to_string()))?
            .into_domain()
    }

    /// 列某职位候选人（按 stage 可选过滤·组织内·创建倒序）。
    pub async fn list_by_job(
        &self,
        job_id: &str,
        stage: Option<CandidateStage>,
        limit: i64,
    ) -> Result<Vec<Candidate>, RecruitingError> {
        let rows: Vec<CandidateRow> = match stage {
            Some(st) => {
                sqlx::query_as(&format!(
                    "SELECT candidate_id, organization_id, job_id, name, email, phone, resume_ref,
                            source, stage, created_at, updated_at
                     FROM {RECRUITING_SCHEMA}.candidate
                     WHERE organization_id = $1 AND job_id = $2 AND stage = $3
                     ORDER BY created_at DESC LIMIT $4"
                ))
                .bind(&self.organization_id)
                .bind(job_id)
                .bind(st.as_str())
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(&format!(
                    "SELECT candidate_id, organization_id, job_id, name, email, phone, resume_ref,
                            source, stage, created_at, updated_at
                     FROM {RECRUITING_SCHEMA}.candidate
                     WHERE organization_id = $1 AND job_id = $2
                     ORDER BY created_at DESC LIMIT $3"
                ))
                .bind(&self.organization_id)
                .bind(job_id)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.into_iter().map(CandidateRow::into_domain).collect()
    }

    /// 筛选推进 / 淘汰（candidate.screen）：阶段状态机流转（校合法跳变）。
    pub async fn set_stage(
        &self,
        candidate_id: &str,
        to: CandidateStage,
    ) -> Result<Candidate, RecruitingError> {
        let candidate = self.get_candidate(candidate_id).await?;
        if !candidate.stage.can_transition_to(to) {
            return Err(RecruitingError::IllegalTransition {
                from: candidate.stage.as_str().to_string(),
                to: to.as_str().to_string(),
            });
        }
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {RECRUITING_SCHEMA}.candidate
             SET stage = $1, updated_at = $2
             WHERE candidate_id = $3 AND organization_id = $4"
        ))
        .bind(to.as_str())
        .bind(now)
        .bind(candidate_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_candidate(candidate_id).await
    }
}

#[derive(sqlx::FromRow)]
struct CandidateRow {
    candidate_id: String,
    organization_id: String,
    job_id: String,
    name: String,
    email: Option<String>,
    phone: Option<String>,
    resume_ref: Option<String>,
    source: Option<String>,
    stage: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl CandidateRow {
    fn into_domain(self) -> Result<Candidate, RecruitingError> {
        Ok(Candidate {
            candidate_id: self.candidate_id,
            organization_id: self.organization_id,
            job_id: self.job_id,
            name: self.name,
            email: self.email,
            phone: self.phone,
            resume_ref: self.resume_ref,
            source: self.source,
            stage: CandidateStage::parse(&self.stage)?,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_stage_roundtrip() {
        for s in [
            CandidateStage::Applied,
            CandidateStage::Screening,
            CandidateStage::Interview,
            CandidateStage::Offer,
            CandidateStage::Hired,
            CandidateStage::Rejected,
        ] {
            assert_eq!(CandidateStage::parse(s.as_str()).unwrap(), s);
        }
        assert!(CandidateStage::parse("x").is_err());
    }

    #[test]
    fn candidate_stage_machine() {
        use CandidateStage::*;
        // 顺序推进。
        assert!(Applied.can_transition_to(Screening));
        assert!(Screening.can_transition_to(Interview));
        assert!(Interview.can_transition_to(Offer));
        assert!(Offer.can_transition_to(Hired));
        // 任意非终态可淘汰。
        assert!(Applied.can_transition_to(Rejected));
        assert!(Screening.can_transition_to(Rejected));
        assert!(Offer.can_transition_to(Rejected));
        // 非法跳变。
        assert!(!Applied.can_transition_to(Interview));
        assert!(!Applied.can_transition_to(Hired));
        assert!(!Screening.can_transition_to(Offer));
        assert!(!Offer.can_transition_to(Applied));
        // 终态不可再动。
        assert!(!Hired.can_transition_to(Rejected));
        assert!(!Rejected.can_transition_to(Hired));
        assert!(Hired.is_terminal() && Rejected.is_terminal());
        assert!(!Applied.is_terminal() && !Offer.is_terminal());
    }
}
