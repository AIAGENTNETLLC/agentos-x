//! 会议签到（calendar schema）。
//!
//! 从 EOS `enterprise_meeting_checkins`（migration 0033）提取重塑单租户。
//! 幂等：同一会议同一 principal 只能签到一次（`UNIQUE(meeting_id, principal_id)`）；
//! 另带 `idempotency_key` 唯一约束防重复提交。签到成功后递增会议 `checkin_count`。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::calendar::{CalendarError, CalendarStore, CALENDAR_SCHEMA};

/// 一条签到记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeetingCheckin {
    pub checkin_id: String,
    pub meeting_id: String,
    pub organization_id: String,
    pub principal_id: String,
    pub principal_type: String,
    pub method: String,
    pub checked_in_at: DateTime<Utc>,
}

/// 签到结果：首次签到 / 幂等命中（已签过·返回原记录语义）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckinOutcome {
    /// 首次签到成功。
    Recorded,
    /// 幂等命中（已签过·不重复计数）。
    AlreadyCheckedIn,
}

impl CalendarStore {
    /// 会议签到（幂等·同会议同 principal 只计一次·递增 checkin_count）。
    ///
    /// `idempotency_key` 用于拦同一提交重放；冲突时返回 [`CheckinOutcome::AlreadyCheckedIn`] 不报错。
    pub async fn checkin_meeting(
        &self,
        meeting_id: &str,
        principal_id: &str,
        principal_type: &str,
        idempotency_key: &str,
        method: &str,
    ) -> Result<CheckinOutcome, CalendarError> {
        let now = Utc::now();
        let checkin_id = format!("chk-{}", Uuid::new_v4());
        let mut tx = self.pool.begin().await?;
        // ON CONFLICT DO NOTHING：(meeting_id, principal_id) 唯一约束命中即幂等不插入。
        let inserted = sqlx::query(&format!(
            "INSERT INTO {CALENDAR_SCHEMA}.meeting_checkins
                (checkin_id, meeting_id, organization_id, principal_id, principal_type,
                 idempotency_key, method, checked_in_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
             ON CONFLICT (meeting_id, principal_id) DO NOTHING"
        ))
        .bind(&checkin_id)
        .bind(meeting_id)
        .bind(&self.organization_id)
        .bind(principal_id)
        .bind(principal_type)
        .bind(idempotency_key)
        .bind(method)
        .bind(now)
        .execute(&mut *tx)
        .await?;

        if inserted.rows_affected() == 0 {
            tx.rollback().await?;
            return Ok(CheckinOutcome::AlreadyCheckedIn);
        }

        // 首次签到 → 递增会议 checkin_count（同事务·组织内）。
        sqlx::query(&format!(
            "UPDATE {CALENDAR_SCHEMA}.meetings
             SET checkin_count = checkin_count + 1, updated_at = $1
             WHERE meeting_id = $2 AND organization_id = $3"
        ))
        .bind(now)
        .bind(meeting_id)
        .bind(&self.organization_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(CheckinOutcome::Recorded)
    }

    /// 列出某会议的签到记录（按签到时间升序）。
    pub async fn list_checkins(
        &self,
        meeting_id: &str,
    ) -> Result<Vec<MeetingCheckin>, CalendarError> {
        let rows: Vec<CheckinRow> = sqlx::query_as(&format!(
            "SELECT checkin_id, meeting_id, organization_id, principal_id, principal_type,
                    method, checked_in_at
             FROM {CALENDAR_SCHEMA}.meeting_checkins
             WHERE meeting_id = $1 AND organization_id = $2
             ORDER BY checked_in_at ASC"
        ))
        .bind(meeting_id)
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(CheckinRow::into_domain).collect())
    }
}

#[derive(sqlx::FromRow)]
struct CheckinRow {
    checkin_id: String,
    meeting_id: String,
    organization_id: String,
    principal_id: String,
    principal_type: String,
    method: String,
    checked_in_at: DateTime<Utc>,
}

impl CheckinRow {
    fn into_domain(self) -> MeetingCheckin {
        MeetingCheckin {
            checkin_id: self.checkin_id,
            meeting_id: self.meeting_id,
            organization_id: self.organization_id,
            principal_id: self.principal_id,
            principal_type: self.principal_type,
            method: self.method,
            checked_in_at: self.checked_in_at,
        }
    }
}
