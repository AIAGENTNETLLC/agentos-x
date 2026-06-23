//! 面试（interview）。
//!
//! 面试结果状态机：pending → pass / fail（pending 用 NULL 落库·pass/fail 为终态）。
//! mode 枚举：onsite / video / phone。组织号取自 [`InstanceContext`]。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::job::{RecruitingError, RECRUITING_SCHEMA};

/// 面试形式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterviewMode {
    /// 现场。
    Onsite,
    /// 视频。
    Video,
    /// 电话。
    Phone,
}

impl InterviewMode {
    /// 落库字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Onsite => "onsite",
            Self::Video => "video",
            Self::Phone => "phone",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Result<Self, RecruitingError> {
        match s {
            "onsite" => Ok(Self::Onsite),
            "video" => Ok(Self::Video),
            "phone" => Ok(Self::Phone),
            other => Err(RecruitingError::InvalidEnum {
                field: "interview_mode",
                value: other.to_string(),
            }),
        }
    }
}

/// 面试结果状态机（pending 用 NULL 落库）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterviewResult {
    /// 待评估。
    Pending,
    /// 通过（终态）。
    Pass,
    /// 未通过（终态）。
    Fail,
}

impl InterviewResult {
    /// 落库字符串（Pending 不落 result 列·返 None）。
    pub fn as_db(&self) -> Option<&'static str> {
        match self {
            Self::Pending => None,
            Self::Pass => Some("pass"),
            Self::Fail => Some("fail"),
        }
    }

    /// 从落库（NULL=pending）解析。
    pub fn parse_db(s: Option<&str>) -> Result<Self, RecruitingError> {
        match s {
            None => Ok(Self::Pending),
            Some("pass") => Ok(Self::Pass),
            Some("fail") => Ok(Self::Fail),
            Some(other) => Err(RecruitingError::InvalidEnum {
                field: "interview_result",
                value: other.to_string(),
            }),
        }
    }

    /// 解析（显式字符串·dispatch 入参用）。
    pub fn parse(s: &str) -> Result<Self, RecruitingError> {
        match s {
            "pending" => Ok(Self::Pending),
            "pass" => Ok(Self::Pass),
            "fail" => Ok(Self::Fail),
            other => Err(RecruitingError::InvalidEnum {
                field: "interview_result",
                value: other.to_string(),
            }),
        }
    }

    /// 是否终态。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Pass | Self::Fail)
    }

    /// 合法流转：仅 pending → {pass, fail}。
    pub fn can_transition_to(&self, to: InterviewResult) -> bool {
        use InterviewResult::*;
        matches!((self, to), (Pending, Pass) | (Pending, Fail))
    }
}

/// 面试。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Interview {
    pub interview_id: String,
    pub organization_id: String,
    pub candidate_id: String,
    pub round: i32,
    pub scheduled_at: DateTime<Utc>,
    /// 面试官 principal（`person:` / `agent:` 前缀·人和 agent 平等）。
    pub interviewer_principal_id: String,
    pub mode: InterviewMode,
    pub result: InterviewResult,
    pub score: Option<i32>,
    pub feedback: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// 面试 store。
#[derive(Clone)]
pub struct InterviewStore {
    pool: PgPool,
    organization_id: String,
}

impl InterviewStore {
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

    /// 幂等建 interview 表（依赖 candidate 表已存）。
    pub async fn ensure_schema(&self) -> Result<(), RecruitingError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {RECRUITING_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {RECRUITING_SCHEMA}.interview (
                interview_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                candidate_id TEXT NOT NULL REFERENCES {RECRUITING_SCHEMA}.candidate(candidate_id) ON DELETE CASCADE,
                round INTEGER NOT NULL DEFAULT 1,
                scheduled_at TIMESTAMPTZ NOT NULL,
                interviewer_principal_id TEXT NOT NULL,
                mode TEXT NOT NULL DEFAULT 'onsite',
                result TEXT,
                score INTEGER,
                feedback TEXT,
                created_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_recruiting_interview_candidate
                ON {RECRUITING_SCHEMA}.interview (organization_id, candidate_id, round)"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 安排面试（interview.schedule）：建面试·result 起 pending（NULL）。
    pub async fn schedule(
        &self,
        candidate_id: &str,
        round: i32,
        scheduled_at: DateTime<Utc>,
        interviewer_principal_id: &str,
        mode: InterviewMode,
    ) -> Result<Interview, RecruitingError> {
        if candidate_id.trim().is_empty() {
            return Err(RecruitingError::Validation("candidate_id must not be empty".into()));
        }
        if interviewer_principal_id.trim().is_empty() {
            return Err(RecruitingError::Validation(
                "interviewer_principal_id must not be empty".into(),
            ));
        }
        if round < 1 {
            return Err(RecruitingError::Validation("round must be >= 1".into()));
        }
        let now = Utc::now();
        let interview_id = format!("intv-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {RECRUITING_SCHEMA}.interview
                (interview_id, organization_id, candidate_id, round, scheduled_at,
                 interviewer_principal_id, mode, result, score, feedback, created_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,NULL,NULL,NULL,$8)"
        ))
        .bind(&interview_id)
        .bind(&self.organization_id)
        .bind(candidate_id)
        .bind(round)
        .bind(scheduled_at)
        .bind(interviewer_principal_id)
        .bind(mode.as_str())
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_interview(&interview_id).await
    }

    /// 读面试。
    pub async fn get_interview(&self, interview_id: &str) -> Result<Interview, RecruitingError> {
        let row: Option<InterviewRow> = sqlx::query_as(&format!(
            "SELECT interview_id, organization_id, candidate_id, round, scheduled_at,
                    interviewer_principal_id, mode, result, score, feedback, created_at
             FROM {RECRUITING_SCHEMA}.interview
             WHERE interview_id = $1 AND organization_id = $2"
        ))
        .bind(interview_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| RecruitingError::NotFound(interview_id.to_string()))?
            .into_domain()
    }

    /// 列某候选人面试（组织内·轮次升序）。
    pub async fn list_by_candidate(
        &self,
        candidate_id: &str,
    ) -> Result<Vec<Interview>, RecruitingError> {
        let rows: Vec<InterviewRow> = sqlx::query_as(&format!(
            "SELECT interview_id, organization_id, candidate_id, round, scheduled_at,
                    interviewer_principal_id, mode, result, score, feedback, created_at
             FROM {RECRUITING_SCHEMA}.interview
             WHERE organization_id = $1 AND candidate_id = $2
             ORDER BY round ASC"
        ))
        .bind(&self.organization_id)
        .bind(candidate_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(InterviewRow::into_domain).collect()
    }

    /// 评估面试（interview.evaluate）：pending→pass/fail·写 score/feedback（校状态机）。
    pub async fn evaluate(
        &self,
        interview_id: &str,
        result: InterviewResult,
        score: Option<i32>,
        feedback: Option<&str>,
    ) -> Result<Interview, RecruitingError> {
        let interview = self.get_interview(interview_id).await?;
        if !interview.result.can_transition_to(result) {
            return Err(RecruitingError::IllegalTransition {
                from: interview
                    .result
                    .as_db()
                    .unwrap_or("pending")
                    .to_string(),
                to: result.as_db().unwrap_or("pending").to_string(),
            });
        }
        let now = Utc::now();
        let _ = now;
        sqlx::query(&format!(
            "UPDATE {RECRUITING_SCHEMA}.interview
             SET result = $1, score = COALESCE($2, score), feedback = COALESCE($3, feedback)
             WHERE interview_id = $4 AND organization_id = $5"
        ))
        .bind(result.as_db())
        .bind(score)
        .bind(feedback)
        .bind(interview_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_interview(interview_id).await
    }
}

#[derive(sqlx::FromRow)]
struct InterviewRow {
    interview_id: String,
    organization_id: String,
    candidate_id: String,
    round: i32,
    scheduled_at: DateTime<Utc>,
    interviewer_principal_id: String,
    mode: String,
    result: Option<String>,
    score: Option<i32>,
    feedback: Option<String>,
    created_at: DateTime<Utc>,
}

impl InterviewRow {
    fn into_domain(self) -> Result<Interview, RecruitingError> {
        Ok(Interview {
            interview_id: self.interview_id,
            organization_id: self.organization_id,
            candidate_id: self.candidate_id,
            round: self.round,
            scheduled_at: self.scheduled_at,
            interviewer_principal_id: self.interviewer_principal_id,
            mode: InterviewMode::parse(&self.mode)?,
            result: InterviewResult::parse_db(self.result.as_deref())?,
            score: self.score,
            feedback: self.feedback,
            created_at: self.created_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interview_mode_roundtrip() {
        for m in [
            InterviewMode::Onsite,
            InterviewMode::Video,
            InterviewMode::Phone,
        ] {
            assert_eq!(InterviewMode::parse(m.as_str()).unwrap(), m);
        }
        assert!(InterviewMode::parse("x").is_err());
    }

    #[test]
    fn interview_result_db_roundtrip() {
        assert_eq!(InterviewResult::parse_db(None).unwrap(), InterviewResult::Pending);
        assert_eq!(
            InterviewResult::parse_db(Some("pass")).unwrap(),
            InterviewResult::Pass
        );
        assert_eq!(
            InterviewResult::parse_db(Some("fail")).unwrap(),
            InterviewResult::Fail
        );
        assert!(InterviewResult::parse_db(Some("x")).is_err());
        assert_eq!(InterviewResult::Pending.as_db(), None);
        assert_eq!(InterviewResult::Pass.as_db(), Some("pass"));
    }

    #[test]
    fn interview_result_machine() {
        use InterviewResult::*;
        assert!(Pending.can_transition_to(Pass));
        assert!(Pending.can_transition_to(Fail));
        assert!(!Pass.can_transition_to(Fail));
        assert!(!Fail.can_transition_to(Pass));
        assert!(!Pending.can_transition_to(Pending));
        assert!(Pass.is_terminal() && Fail.is_terminal());
        assert!(!Pending.is_terminal());
    }
}
