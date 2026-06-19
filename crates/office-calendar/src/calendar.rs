//! 日历事件 + 会议领域类型 + 状态机 + CRUD（calendar schema）。
//!
//! 从 EOS `enterprise_calendar_events` / `enterprise_meetings`（migration 0020/0055）提取重塑单租户：
//! 删 `organization_id` 多租户 WHERE 外壳，组织号退化为 [`InstanceContext`] 实例级常量。
//! 参与人/与会人以 JSONB 存（与 EOS 一致）；会议室冲突检测见 [`crate::room`]；签到/纪要见本模块下方。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use office_suite_core::InstanceContext;

/// 日历会议专用 PG schema 名（与 office/fapiao/gating/memory 隔离·见施工方案 §4）。
pub const CALENDAR_SCHEMA: &str = "calendar";

/// 会议状态机：scheduled → started → ended。任意非终态可 canceled 取消。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeetingStatus {
    /// 已排期（未开始）。
    Scheduled,
    /// 进行中。
    Started,
    /// 已结束。
    Ended,
    /// 已取消。
    Canceled,
}

impl MeetingStatus {
    /// 稳定字符串（落库值）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Started => "started",
            Self::Ended => "ended",
            Self::Canceled => "canceled",
        }
    }

    /// 从落库字符串解析。
    pub fn parse(s: &str) -> Result<Self, CalendarError> {
        match s {
            "scheduled" => Ok(Self::Scheduled),
            "started" => Ok(Self::Started),
            "ended" => Ok(Self::Ended),
            "canceled" => Ok(Self::Canceled),
            other => Err(CalendarError::InvalidStatus(other.to_string())),
        }
    }

    /// 是否终态（不可再流转）。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Ended | Self::Canceled)
    }

    /// 校验状态流转合法性（拦非法跳变）。
    /// 合法：scheduled→started / started→ended / (scheduled|started)→canceled。终态不可再转。
    pub fn can_transition_to(&self, to: MeetingStatus) -> bool {
        use MeetingStatus::*;
        matches!(
            (self, to),
            (Scheduled, Started) | (Started, Ended) | (Scheduled, Canceled) | (Started, Canceled)
        )
    }
}

/// 日历会议错误。
#[derive(Debug, Error)]
pub enum CalendarError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("calendar event not found: {0}")]
    EventNotFound(String),
    #[error("meeting not found: {0}")]
    MeetingNotFound(String),
    #[error("invalid meeting status: {0}")]
    InvalidStatus(String),
    #[error("illegal meeting status transition: {from} -> {to}")]
    IllegalTransition { from: String, to: String },
    #[error("validation: {0}")]
    Validation(String),
}

/// 参与人（人 / agent 对等·`principal_id` + `principal_type`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Participant {
    pub principal_id: String,
    /// `person` / `agent`（对齐 AgentNet 对等理念）。
    pub principal_type: String,
}

/// 日历事件（一个日程条目）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarEvent {
    pub event_id: String,
    pub organization_id: String,
    pub title: String,
    pub description: Option<String>,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub location: Option<String>,
    pub time_zone: String,
    pub organizer: Participant,
    pub attendees: Vec<Participant>,
    pub reminder_minutes: Option<i32>,
    /// 关联会议 id（事件由会议生成时非空）。
    pub linked_meeting_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建日历事件入参（id/时间戳由 store 生成）。
#[derive(Debug, Clone)]
pub struct NewCalendarEvent {
    pub title: String,
    pub description: Option<String>,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub location: Option<String>,
    pub time_zone: String,
    pub organizer: Participant,
    pub attendees: Vec<Participant>,
    pub reminder_minutes: Option<i32>,
}

/// 会议（可绑定日历事件 + 会议室）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meeting {
    pub meeting_id: String,
    pub organization_id: String,
    pub title: String,
    pub calendar_event_id: Option<String>,
    pub meeting_room_id: Option<String>,
    pub status: MeetingStatus,
    pub organizer: Participant,
    pub participants: Vec<Participant>,
    pub checkin_count: i32,
    pub minutes_doc_id: Option<String>,
    /// 从纪要提取出的 task id 列表（migration 0077 重塑）。
    pub extracted_task_ids: Vec<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建会议入参。
#[derive(Debug, Clone)]
pub struct NewMeeting {
    pub title: String,
    pub calendar_event_id: Option<String>,
    pub meeting_room_id: Option<String>,
    pub organizer: Participant,
    pub participants: Vec<Participant>,
}

/// 日历会议 store（持有内置 PG 池 + 单租户组织号常量）。
#[derive(Clone)]
pub struct CalendarStore {
    pub(crate) pool: PgPool,
    pub(crate) organization_id: String,
}

impl CalendarStore {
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

    /// 内部连接池（供 room / minutes 子模块复用）。
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// 组织号（实例级常量）。
    pub fn organization_id(&self) -> &str {
        &self.organization_id
    }

    /// 幂等建 calendar schema + 全部表（与 migrations/0001 一致·首启自建·空库零数据）。
    pub async fn ensure_schema(&self) -> Result<(), CalendarError> {
        let stmts = crate::schema::create_statements();
        for stmt in stmts {
            sqlx::query(&stmt).execute(&self.pool).await?;
        }
        Ok(())
    }

    // ── 日历事件 CRUD ──────────────────────────────────────────────

    /// 创建一条日历事件（start < end 校验）。
    pub async fn create_event(
        &self,
        new: NewCalendarEvent,
    ) -> Result<CalendarEvent, CalendarError> {
        if new.title.trim().is_empty() {
            return Err(CalendarError::Validation("title must not be empty".into()));
        }
        if new.end_time <= new.start_time {
            return Err(CalendarError::Validation(
                "end_time must be after start_time".into(),
            ));
        }
        let now = Utc::now();
        let event_id = format!("cev-{}", Uuid::new_v4());
        let attendees_json = serde_json::to_value(&new.attendees).unwrap_or(serde_json::json!([]));
        sqlx::query(&format!(
            "INSERT INTO {CALENDAR_SCHEMA}.calendar_events
                (event_id, organization_id, title, description, start_time, end_time, location,
                 time_zone, organizer_principal_id, organizer_principal_type, attendees,
                 reminder_minutes, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)"
        ))
        .bind(&event_id)
        .bind(&self.organization_id)
        .bind(&new.title)
        .bind(&new.description)
        .bind(new.start_time)
        .bind(new.end_time)
        .bind(&new.location)
        .bind(&new.time_zone)
        .bind(&new.organizer.principal_id)
        .bind(&new.organizer.principal_type)
        .bind(&attendees_json)
        .bind(new.reminder_minutes)
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await?;

        Ok(CalendarEvent {
            event_id,
            organization_id: self.organization_id.clone(),
            title: new.title,
            description: new.description,
            start_time: new.start_time,
            end_time: new.end_time,
            location: new.location,
            time_zone: new.time_zone,
            organizer: new.organizer,
            attendees: new.attendees,
            reminder_minutes: new.reminder_minutes,
            linked_meeting_id: None,
            created_at: now,
            updated_at: now,
        })
    }

    /// 读一条日历事件（组织内·按 event_id）。
    pub async fn get_event(&self, event_id: &str) -> Result<CalendarEvent, CalendarError> {
        let row: Option<CalendarEventRow> = sqlx::query_as(&format!(
            "SELECT event_id, organization_id, title, description, start_time, end_time, location,
                    time_zone, organizer_principal_id, organizer_principal_type, attendees,
                    reminder_minutes, linked_meeting_id, created_at, updated_at
             FROM {CALENDAR_SCHEMA}.calendar_events
             WHERE event_id = $1 AND organization_id = $2"
        ))
        .bind(event_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| CalendarError::EventNotFound(event_id.to_string()))?
            .into_domain()
    }

    /// 列出某时间窗内的日历事件（半开窗重叠·按 start_time 升序·limit）。
    /// 复用半开重叠语义：`event.start < window_end AND event.end > window_start`。
    pub async fn list_events_in_window(
        &self,
        window_start: DateTime<Utc>,
        window_end: DateTime<Utc>,
        limit: i64,
    ) -> Result<Vec<CalendarEvent>, CalendarError> {
        let rows: Vec<CalendarEventRow> = sqlx::query_as(&format!(
            "SELECT event_id, organization_id, title, description, start_time, end_time, location,
                    time_zone, organizer_principal_id, organizer_principal_type, attendees,
                    reminder_minutes, linked_meeting_id, created_at, updated_at
             FROM {CALENDAR_SCHEMA}.calendar_events
             WHERE organization_id = $1 AND start_time < $3 AND end_time > $2
             ORDER BY start_time ASC LIMIT $4"
        ))
        .bind(&self.organization_id)
        .bind(window_start)
        .bind(window_end)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(CalendarEventRow::into_domain).collect()
    }

    // ── 会议 CRUD + 状态机 ──────────────────────────────────────────

    /// 创建一个会议（状态固定起 Scheduled）。
    pub async fn create_meeting(&self, new: NewMeeting) -> Result<Meeting, CalendarError> {
        if new.title.trim().is_empty() {
            return Err(CalendarError::Validation("title must not be empty".into()));
        }
        let now = Utc::now();
        let meeting_id = format!("mtg-{}", Uuid::new_v4());
        let participants_json =
            serde_json::to_value(&new.participants).unwrap_or(serde_json::json!([]));
        sqlx::query(&format!(
            "INSERT INTO {CALENDAR_SCHEMA}.meetings
                (meeting_id, organization_id, title, calendar_event_id, meeting_room_id, status,
                 organizer_principal_id, organizer_principal_type, participants, checkin_count,
                 extracted_task_ids, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,0,'[]'::jsonb,$10,$11)"
        ))
        .bind(&meeting_id)
        .bind(&self.organization_id)
        .bind(&new.title)
        .bind(&new.calendar_event_id)
        .bind(&new.meeting_room_id)
        .bind(MeetingStatus::Scheduled.as_str())
        .bind(&new.organizer.principal_id)
        .bind(&new.organizer.principal_type)
        .bind(&participants_json)
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await?;

        Ok(Meeting {
            meeting_id,
            organization_id: self.organization_id.clone(),
            title: new.title,
            calendar_event_id: new.calendar_event_id,
            meeting_room_id: new.meeting_room_id,
            status: MeetingStatus::Scheduled,
            organizer: new.organizer,
            participants: new.participants,
            checkin_count: 0,
            minutes_doc_id: None,
            extracted_task_ids: Vec::new(),
            started_at: None,
            ended_at: None,
            created_at: now,
            updated_at: now,
        })
    }

    /// 读一个会议（组织内·按 meeting_id）。
    pub async fn get_meeting(&self, meeting_id: &str) -> Result<Meeting, CalendarError> {
        let row: Option<MeetingRow> = sqlx::query_as(&format!(
            "SELECT meeting_id, organization_id, title, calendar_event_id, meeting_room_id, status,
                    organizer_principal_id, organizer_principal_type, participants, checkin_count,
                    minutes_doc_id, extracted_task_ids, started_at, ended_at, created_at, updated_at
             FROM {CALENDAR_SCHEMA}.meetings
             WHERE meeting_id = $1 AND organization_id = $2"
        ))
        .bind(meeting_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| CalendarError::MeetingNotFound(meeting_id.to_string()))?
            .into_domain()
    }

    /// 会议状态流转（校合法性·拦非法跳变·started/ended 落时间戳）。
    pub async fn transition_meeting(
        &self,
        meeting_id: &str,
        to: MeetingStatus,
    ) -> Result<Meeting, CalendarError> {
        let current = self.get_meeting(meeting_id).await?;
        if !current.status.can_transition_to(to) {
            return Err(CalendarError::IllegalTransition {
                from: current.status.as_str().to_string(),
                to: to.as_str().to_string(),
            });
        }
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {CALENDAR_SCHEMA}.meetings
             SET status = $1, updated_at = $2,
                 started_at = CASE WHEN $1 = 'started' AND started_at IS NULL THEN $2 ELSE started_at END,
                 ended_at = CASE WHEN $1 = 'ended' AND ended_at IS NULL THEN $2 ELSE ended_at END
             WHERE meeting_id = $3 AND organization_id = $4"
        ))
        .bind(to.as_str())
        .bind(now)
        .bind(meeting_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_meeting(meeting_id).await
    }

    /// 列出某状态会议（组织内·按 created_at 倒序·limit）。
    pub async fn list_meetings(
        &self,
        status: Option<MeetingStatus>,
        limit: i64,
    ) -> Result<Vec<Meeting>, CalendarError> {
        let base = format!(
            "SELECT meeting_id, organization_id, title, calendar_event_id, meeting_room_id, status,
                    organizer_principal_id, organizer_principal_type, participants, checkin_count,
                    minutes_doc_id, extracted_task_ids, started_at, ended_at, created_at, updated_at
             FROM {CALENDAR_SCHEMA}.meetings WHERE organization_id = $1"
        );
        let rows: Vec<MeetingRow> = match status {
            Some(st) => {
                sqlx::query_as(&format!("{base} AND status = $2 ORDER BY created_at DESC LIMIT $3"))
                    .bind(&self.organization_id)
                    .bind(st.as_str())
                    .bind(limit)
                    .fetch_all(&self.pool)
                    .await?
            }
            None => {
                sqlx::query_as(&format!("{base} ORDER BY created_at DESC LIMIT $2"))
                    .bind(&self.organization_id)
                    .bind(limit)
                    .fetch_all(&self.pool)
                    .await?
            }
        };
        rows.into_iter().map(MeetingRow::into_domain).collect()
    }
}

// ── sqlx 行映射 ─────────────────────────────────────────────────────

#[derive(sqlx::FromRow)]
pub(crate) struct CalendarEventRow {
    event_id: String,
    organization_id: String,
    title: String,
    description: Option<String>,
    start_time: DateTime<Utc>,
    end_time: DateTime<Utc>,
    location: Option<String>,
    time_zone: String,
    organizer_principal_id: String,
    organizer_principal_type: String,
    attendees: serde_json::Value,
    reminder_minutes: Option<i32>,
    linked_meeting_id: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl CalendarEventRow {
    fn into_domain(self) -> Result<CalendarEvent, CalendarError> {
        let attendees: Vec<Participant> =
            serde_json::from_value(self.attendees).unwrap_or_default();
        Ok(CalendarEvent {
            event_id: self.event_id,
            organization_id: self.organization_id,
            title: self.title,
            description: self.description,
            start_time: self.start_time,
            end_time: self.end_time,
            location: self.location,
            time_zone: self.time_zone,
            organizer: Participant {
                principal_id: self.organizer_principal_id,
                principal_type: self.organizer_principal_type,
            },
            attendees,
            reminder_minutes: self.reminder_minutes,
            linked_meeting_id: self.linked_meeting_id,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(crate) struct MeetingRow {
    meeting_id: String,
    organization_id: String,
    title: String,
    calendar_event_id: Option<String>,
    meeting_room_id: Option<String>,
    status: String,
    organizer_principal_id: String,
    organizer_principal_type: String,
    participants: serde_json::Value,
    checkin_count: i32,
    minutes_doc_id: Option<String>,
    extracted_task_ids: serde_json::Value,
    started_at: Option<DateTime<Utc>>,
    ended_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl MeetingRow {
    fn into_domain(self) -> Result<Meeting, CalendarError> {
        let participants: Vec<Participant> =
            serde_json::from_value(self.participants).unwrap_or_default();
        let extracted_task_ids: Vec<String> =
            serde_json::from_value(self.extracted_task_ids).unwrap_or_default();
        Ok(Meeting {
            meeting_id: self.meeting_id,
            organization_id: self.organization_id,
            title: self.title,
            calendar_event_id: self.calendar_event_id,
            meeting_room_id: self.meeting_room_id,
            status: MeetingStatus::parse(&self.status)?,
            organizer: Participant {
                principal_id: self.organizer_principal_id,
                principal_type: self.organizer_principal_type,
            },
            participants,
            checkin_count: self.checkin_count,
            minutes_doc_id: self.minutes_doc_id,
            extracted_task_ids,
            started_at: self.started_at,
            ended_at: self.ended_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meeting_status_roundtrip() {
        for s in [
            MeetingStatus::Scheduled,
            MeetingStatus::Started,
            MeetingStatus::Ended,
            MeetingStatus::Canceled,
        ] {
            assert_eq!(MeetingStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(MeetingStatus::parse("bogus").is_err());
    }

    #[test]
    fn meeting_status_legal_transitions() {
        use MeetingStatus::*;
        assert!(Scheduled.can_transition_to(Started));
        assert!(Started.can_transition_to(Ended));
        assert!(Scheduled.can_transition_to(Canceled));
        assert!(Started.can_transition_to(Canceled));
    }

    #[test]
    fn meeting_status_illegal_transitions_rejected() {
        use MeetingStatus::*;
        assert!(!Scheduled.can_transition_to(Ended)); // 跳级
        assert!(!Ended.can_transition_to(Started)); // 终态再转
        assert!(!Canceled.can_transition_to(Started));
        assert!(!Started.can_transition_to(Scheduled)); // 倒退
        assert!(Ended.is_terminal());
        assert!(Canceled.is_terminal());
        assert!(!Started.is_terminal());
    }
}
