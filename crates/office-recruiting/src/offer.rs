//! offer（offer）+ 录用转入职交接（hire_handoff）。
//!
//! offer 状态机：issued → accepted / declined / withdrawn（accepted/declined/withdrawn 为终态）。
//! `offer.issue` 对外承诺·标 approval_required；`hire_handoff` 校 offer=accepted 后返 hr 建档载荷
//! （**不直接写 hr schema**·跨域写由编排层转调 office.hr.employee.manage）·标 approval_required。
//! 组织号取自 [`InstanceContext`]。

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::job::{RecruitingError, RECRUITING_SCHEMA};

/// offer 状态机。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfferStatus {
    /// 已发放（待候选人决定）。
    Issued,
    /// 候选人接受（终态）。
    Accepted,
    /// 候选人拒绝（终态）。
    Declined,
    /// 公司撤回（终态）。
    Withdrawn,
}

impl OfferStatus {
    /// 落库字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Issued => "issued",
            Self::Accepted => "accepted",
            Self::Declined => "declined",
            Self::Withdrawn => "withdrawn",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Result<Self, RecruitingError> {
        match s {
            "issued" => Ok(Self::Issued),
            "accepted" => Ok(Self::Accepted),
            "declined" => Ok(Self::Declined),
            "withdrawn" => Ok(Self::Withdrawn),
            other => Err(RecruitingError::InvalidEnum {
                field: "offer_status",
                value: other.to_string(),
            }),
        }
    }

    /// 是否终态。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Accepted | Self::Declined | Self::Withdrawn)
    }

    /// 合法流转：仅 issued → {accepted, declined, withdrawn}。
    pub fn can_transition_to(&self, to: OfferStatus) -> bool {
        use OfferStatus::*;
        matches!(
            (self, to),
            (Issued, Accepted) | (Issued, Declined) | (Issued, Withdrawn)
        )
    }
}

/// offer。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Offer {
    pub offer_id: String,
    pub organization_id: String,
    pub candidate_id: String,
    pub status: OfferStatus,
    /// 薪资（自由文本·避免硬编码币种/结构）。
    pub salary: Option<String>,
    pub start_date: Option<NaiveDate>,
    pub terms: Option<String>,
    pub issued_by_principal_id: String,
    pub decided_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 录用转入职交接载荷（不写 hr·由编排层转调 office.hr.employee.manage create）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HireHandoff {
    pub candidate_id: String,
    pub offer_id: String,
    /// 候选人 principal（入职建档用·若候选人尚无 principal 则为 None·由编排层先建身份）。
    pub principal_id: Option<String>,
    pub name: String,
    /// 目标部门（来自 job·软关联·可空）。
    pub department_id: Option<String>,
    /// 目标岗位（来自 job.title）。
    pub position: Option<String>,
    /// 入职日（来自 offer.start_date·可空）。
    pub hire_date: Option<NaiveDate>,
}

/// offer store。
#[derive(Clone)]
pub struct OfferStore {
    pool: PgPool,
    organization_id: String,
}

impl OfferStore {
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

    /// 幂等建 offer 表（依赖 candidate 表已存）。
    pub async fn ensure_schema(&self) -> Result<(), RecruitingError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {RECRUITING_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {RECRUITING_SCHEMA}.offer (
                offer_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                candidate_id TEXT NOT NULL REFERENCES {RECRUITING_SCHEMA}.candidate(candidate_id) ON DELETE CASCADE,
                status TEXT NOT NULL DEFAULT 'issued',
                salary TEXT,
                start_date DATE,
                terms TEXT,
                issued_by_principal_id TEXT NOT NULL,
                decided_at TIMESTAMPTZ,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_recruiting_offer_candidate
                ON {RECRUITING_SCHEMA}.offer (organization_id, candidate_id, status)"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 发放 offer（offer.issue·approval_required）：建 offer·status 起 issued。
    pub async fn issue(
        &self,
        candidate_id: &str,
        issued_by_principal_id: &str,
        salary: Option<&str>,
        start_date: Option<NaiveDate>,
        terms: Option<&str>,
    ) -> Result<Offer, RecruitingError> {
        if candidate_id.trim().is_empty() {
            return Err(RecruitingError::Validation("candidate_id must not be empty".into()));
        }
        if issued_by_principal_id.trim().is_empty() {
            return Err(RecruitingError::Validation(
                "issued_by_principal_id must not be empty".into(),
            ));
        }
        let now = Utc::now();
        let offer_id = format!("offer-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {RECRUITING_SCHEMA}.offer
                (offer_id, organization_id, candidate_id, status, salary, start_date, terms,
                 issued_by_principal_id, created_at, updated_at)
             VALUES ($1,$2,$3,'issued',$4,$5,$6,$7,$8,$8)"
        ))
        .bind(&offer_id)
        .bind(&self.organization_id)
        .bind(candidate_id)
        .bind(salary)
        .bind(start_date)
        .bind(terms)
        .bind(issued_by_principal_id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_offer(&offer_id).await
    }

    /// 读 offer。
    pub async fn get_offer(&self, offer_id: &str) -> Result<Offer, RecruitingError> {
        let row: Option<OfferRow> = sqlx::query_as(&format!(
            "SELECT offer_id, organization_id, candidate_id, status, salary, start_date, terms,
                    issued_by_principal_id, decided_at, created_at, updated_at
             FROM {RECRUITING_SCHEMA}.offer
             WHERE offer_id = $1 AND organization_id = $2"
        ))
        .bind(offer_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| RecruitingError::NotFound(offer_id.to_string()))?
            .into_domain()
    }

    /// 列某候选人 offer（组织内·创建倒序）。
    pub async fn list_by_candidate(
        &self,
        candidate_id: &str,
    ) -> Result<Vec<Offer>, RecruitingError> {
        let rows: Vec<OfferRow> = sqlx::query_as(&format!(
            "SELECT offer_id, organization_id, candidate_id, status, salary, start_date, terms,
                    issued_by_principal_id, decided_at, created_at, updated_at
             FROM {RECRUITING_SCHEMA}.offer
             WHERE organization_id = $1 AND candidate_id = $2
             ORDER BY created_at DESC"
        ))
        .bind(&self.organization_id)
        .bind(candidate_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(OfferRow::into_domain).collect()
    }

    /// 裁决 offer（offer.decide）：issued→accepted/declined/withdrawn·校状态机。
    pub async fn decide(
        &self,
        offer_id: &str,
        to: OfferStatus,
    ) -> Result<Offer, RecruitingError> {
        let offer = self.get_offer(offer_id).await?;
        if !offer.status.can_transition_to(to) {
            return Err(RecruitingError::IllegalTransition {
                from: offer.status.as_str().to_string(),
                to: to.as_str().to_string(),
            });
        }
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {RECRUITING_SCHEMA}.offer
             SET status = $1, decided_at = $2, updated_at = $2
             WHERE offer_id = $3 AND organization_id = $4"
        ))
        .bind(to.as_str())
        .bind(now)
        .bind(offer_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_offer(offer_id).await
    }
}

#[derive(sqlx::FromRow)]
struct OfferRow {
    offer_id: String,
    organization_id: String,
    candidate_id: String,
    status: String,
    salary: Option<String>,
    start_date: Option<NaiveDate>,
    terms: Option<String>,
    issued_by_principal_id: String,
    decided_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl OfferRow {
    fn into_domain(self) -> Result<Offer, RecruitingError> {
        Ok(Offer {
            offer_id: self.offer_id,
            organization_id: self.organization_id,
            candidate_id: self.candidate_id,
            status: OfferStatus::parse(&self.status)?,
            salary: self.salary,
            start_date: self.start_date,
            terms: self.terms,
            issued_by_principal_id: self.issued_by_principal_id,
            decided_at: self.decided_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offer_status_roundtrip() {
        for s in [
            OfferStatus::Issued,
            OfferStatus::Accepted,
            OfferStatus::Declined,
            OfferStatus::Withdrawn,
        ] {
            assert_eq!(OfferStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(OfferStatus::parse("x").is_err());
    }

    #[test]
    fn offer_status_machine() {
        use OfferStatus::*;
        assert!(Issued.can_transition_to(Accepted));
        assert!(Issued.can_transition_to(Declined));
        assert!(Issued.can_transition_to(Withdrawn));
        assert!(!Accepted.can_transition_to(Declined));
        assert!(!Declined.can_transition_to(Accepted));
        assert!(!Issued.can_transition_to(Issued));
        assert!(Accepted.is_terminal() && Declined.is_terminal() && Withdrawn.is_terminal());
        assert!(!Issued.is_terminal());
    }
}
