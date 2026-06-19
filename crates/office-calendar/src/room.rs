//! 会议室 + 预订 + 冲突检测（calendar schema）。
//!
//! 从 EOS `enterprise_meeting_rooms` / `enterprise_meeting_room_bookings`（migration 0020/0076）
//! 及 `persistence.rs::meeting_room_availability` / `create_meeting_room_booking` 提取重塑单租户。
//!
//! 冲突检测语义（与 EOS 完全一致）：
//! - 只对 **active**（`pending` / `confirmed`）预订做重叠判定，已取消（`canceled`）不算冲突。
//! - 半开重叠谓词 `existing.start < new.end AND existing.end > new.start`（见 [`crate::conflict`]）。
//! - 写预订用 `pg_advisory_xact_lock` 串行化同会议室并发预订，锁内**重查冲突**再插入
//!   （EOS 的 check-then-act 防 TOCTOU 竞态原样保留）。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::calendar::{CalendarError, CalendarStore, CALENDAR_SCHEMA};
use crate::conflict::TimeRange;

/// 预订状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BookingStatus {
    /// 待确认。
    Pending,
    /// 已确认。
    Confirmed,
    /// 已取消（不参与冲突判定）。
    Canceled,
}

impl BookingStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Confirmed => "confirmed",
            Self::Canceled => "canceled",
        }
    }

    pub fn parse(s: &str) -> Result<Self, CalendarError> {
        match s {
            "pending" => Ok(Self::Pending),
            "confirmed" => Ok(Self::Confirmed),
            "canceled" => Ok(Self::Canceled),
            other => Err(CalendarError::InvalidStatus(other.to_string())),
        }
    }

    /// 是否参与冲突判定（active = pending|confirmed）。
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Pending | Self::Confirmed)
    }
}

/// 会议室。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeetingRoom {
    pub room_id: String,
    pub organization_id: String,
    pub name: String,
    pub capacity: i32,
    pub location: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 会议室预订。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomBooking {
    pub booking_id: String,
    pub organization_id: String,
    pub room_id: String,
    pub meeting_id: Option<String>,
    pub booker_principal_id: String,
    pub booker_principal_type: String,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub status: BookingStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建预订入参。
#[derive(Debug, Clone)]
pub struct NewRoomBooking {
    pub room_id: String,
    pub meeting_id: Option<String>,
    pub booker_principal_id: String,
    pub booker_principal_type: String,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
}

/// 创建预订的结果：成功落库 / 冲突（返回冲突的已有预订列表）。
#[derive(Debug, Clone)]
pub enum BookingOutcome {
    /// 无冲突·已落库。
    Booked(RoomBooking),
    /// 与已有 active 预订冲突·未落库。
    Conflict(Vec<RoomBooking>),
}

impl CalendarStore {
    /// 创建会议室。
    pub async fn create_room(
        &self,
        name: &str,
        capacity: i32,
        location: Option<&str>,
    ) -> Result<MeetingRoom, CalendarError> {
        if name.trim().is_empty() {
            return Err(CalendarError::Validation("room name must not be empty".into()));
        }
        let now = Utc::now();
        let room_id = format!("room-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {CALENDAR_SCHEMA}.meeting_rooms
                (room_id, organization_id, name, capacity, location, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7)"
        ))
        .bind(&room_id)
        .bind(&self.organization_id)
        .bind(name)
        .bind(capacity)
        .bind(location)
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(MeetingRoom {
            room_id,
            organization_id: self.organization_id.clone(),
            name: name.to_string(),
            capacity,
            location: location.map(|s| s.to_string()),
            created_at: now,
            updated_at: now,
        })
    }

    /// 查询某会议室在给定时间窗的可用性（返回 active 冲突预订列表·重塑 meeting_room_availability）。
    ///
    /// 半开重叠谓词 `start_time < $end AND end_time > $start` + status active 过滤，与 EOS 一致。
    pub async fn meeting_room_availability(
        &self,
        room_id: &str,
        start_time: DateTime<Utc>,
        end_time: DateTime<Utc>,
    ) -> Result<Vec<RoomBooking>, CalendarError> {
        let rows: Vec<RoomBookingRow> = sqlx::query_as(&format!(
            "SELECT booking_id, organization_id, room_id, meeting_id,
                    booker_principal_id, booker_principal_type, start_time, end_time, status,
                    created_at, updated_at
             FROM {CALENDAR_SCHEMA}.meeting_room_bookings
             WHERE organization_id = $1 AND room_id = $2
               AND status IN ('pending','confirmed')
               AND start_time < $4 AND end_time > $3
             ORDER BY start_time ASC"
        ))
        .bind(&self.organization_id)
        .bind(room_id)
        .bind(start_time)
        .bind(end_time)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(RoomBookingRow::into_domain).collect()
    }

    /// 创建会议室预订（advisory-lock 串行化 + 锁内重查冲突·防 TOCTOU·重塑 create_meeting_room_booking）。
    ///
    /// 校验 start < end；取同 (org, room) advisory xact 锁；锁内用半开重叠 + active 过滤重查；
    /// 有冲突 → 回滚返回 [`BookingOutcome::Conflict`]；无冲突 → 落库返回 [`BookingOutcome::Booked`]。
    pub async fn create_room_booking(
        &self,
        new: NewRoomBooking,
    ) -> Result<BookingOutcome, CalendarError> {
        // start < end 领域校验（脱库·复用 TimeRange）。
        TimeRange::new(new.start_time, new.end_time)
            .map_err(|e| CalendarError::Validation(e.to_string()))?;

        let now = Utc::now();
        let booking_id = format!("rbk-{}", Uuid::new_v4());
        let mut tx = self.pool.begin().await?;

        // 同 (org, room) 串行化并发预订（与 EOS pg_advisory_xact_lock(hashtext(...)) 一致）。
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
            .bind(format!(
                "meeting_room_booking:{}:{}",
                self.organization_id, new.room_id
            ))
            .execute(&mut *tx)
            .await?;

        // 锁内重查冲突（active + 半开重叠）。
        let conflict_rows: Vec<RoomBookingRow> = sqlx::query_as(&format!(
            "SELECT booking_id, organization_id, room_id, meeting_id,
                    booker_principal_id, booker_principal_type, start_time, end_time, status,
                    created_at, updated_at
             FROM {CALENDAR_SCHEMA}.meeting_room_bookings
             WHERE organization_id = $1 AND room_id = $2
               AND status IN ('pending','confirmed')
               AND start_time < $4 AND end_time > $3
             ORDER BY start_time ASC"
        ))
        .bind(&self.organization_id)
        .bind(&new.room_id)
        .bind(new.start_time)
        .bind(new.end_time)
        .fetch_all(&mut *tx)
        .await?;

        if !conflict_rows.is_empty() {
            tx.rollback().await?;
            let conflicts = conflict_rows
                .into_iter()
                .map(RoomBookingRow::into_domain)
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(BookingOutcome::Conflict(conflicts));
        }

        sqlx::query(&format!(
            "INSERT INTO {CALENDAR_SCHEMA}.meeting_room_bookings
                (booking_id, organization_id, room_id, meeting_id, booker_principal_id,
                 booker_principal_type, start_time, end_time, status, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"
        ))
        .bind(&booking_id)
        .bind(&self.organization_id)
        .bind(&new.room_id)
        .bind(&new.meeting_id)
        .bind(&new.booker_principal_id)
        .bind(&new.booker_principal_type)
        .bind(new.start_time)
        .bind(new.end_time)
        .bind(BookingStatus::Pending.as_str())
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        Ok(BookingOutcome::Booked(RoomBooking {
            booking_id,
            organization_id: self.organization_id.clone(),
            room_id: new.room_id,
            meeting_id: new.meeting_id,
            booker_principal_id: new.booker_principal_id,
            booker_principal_type: new.booker_principal_type,
            start_time: new.start_time,
            end_time: new.end_time,
            status: BookingStatus::Pending,
            created_at: now,
            updated_at: now,
        }))
    }

    /// 取消预订（置 canceled·之后不再参与冲突判定·让出时段）。
    pub async fn cancel_room_booking(&self, booking_id: &str) -> Result<(), CalendarError> {
        sqlx::query(&format!(
            "UPDATE {CALENDAR_SCHEMA}.meeting_room_bookings
             SET status = 'canceled', updated_at = $1
             WHERE booking_id = $2 AND organization_id = $3"
        ))
        .bind(Utc::now())
        .bind(booking_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[derive(sqlx::FromRow)]
pub(crate) struct RoomBookingRow {
    booking_id: String,
    organization_id: String,
    room_id: String,
    meeting_id: Option<String>,
    booker_principal_id: String,
    booker_principal_type: String,
    start_time: DateTime<Utc>,
    end_time: DateTime<Utc>,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl RoomBookingRow {
    fn into_domain(self) -> Result<RoomBooking, CalendarError> {
        Ok(RoomBooking {
            booking_id: self.booking_id,
            organization_id: self.organization_id,
            room_id: self.room_id,
            meeting_id: self.meeting_id,
            booker_principal_id: self.booker_principal_id,
            booker_principal_type: self.booker_principal_type,
            start_time: self.start_time,
            end_time: self.end_time,
            status: BookingStatus::parse(&self.status)?,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn booking_status_roundtrip_and_active() {
        for s in [BookingStatus::Pending, BookingStatus::Confirmed, BookingStatus::Canceled] {
            assert_eq!(BookingStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(BookingStatus::Pending.is_active());
        assert!(BookingStatus::Confirmed.is_active());
        assert!(!BookingStatus::Canceled.is_active());
        assert!(BookingStatus::parse("bogus").is_err());
    }
}
