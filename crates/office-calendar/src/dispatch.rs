//! office-calendar dispatch 函数（6 能力：schedule/reschedule/room.book/availability.query/checkin/minutes）。
//!
//! 所有能力都依赖内置 PG（`CalendarStore`·从 `backend.pool()` 构造）。
//!
//! # 能力路由
//! | cap_id | 实现 | 说明 |
//! |---|---|---|
//! | `office.calendar.event.schedule` | `event_schedule` | 创建日历事件 + 会议 |
//! | `office.calendar.event.reschedule` | `event_reschedule` | 取消旧会议 + 创建新事件（无 reschedule 方法·用 cancel+create） |
//! | `office.calendar.room.book` | `room_book` | 预订会议室（带 advisory-lock 冲突检测） |
//! | `office.calendar.availability.query` | `availability_query` | 查会议室空闲时段（只读） |
//! | `office.calendar.meeting.checkin` | `meeting_checkin` | 会议签到（幂等） |
//! | `office.calendar.meeting.minutes` | `meeting_minutes` | 落纪要 doc 指针 + 提取 action item |

use chrono::DateTime;
use serde::Deserialize;

use office_suite_core::{InstanceContext, OfficePgBackend, OfficeDispatchError};

use crate::{
    calendar::{CalendarStore, MeetingStatus, NewCalendarEvent, NewMeeting, Participant},
    capability::capability_ids,
    room::NewRoomBooking,
    BookingOutcome,
};

// ── 入参 struct ───────────────────────────────────────────────────────

/// event.schedule 入参。
#[derive(Debug, Deserialize)]
struct ScheduleArgs {
    title: String,
    #[serde(default)]
    description: Option<String>,
    /// RFC3339 UTC 时间字符串。
    start_time: String,
    end_time: String,
    #[serde(default)]
    location: Option<String>,
    #[serde(default = "default_tz")]
    time_zone: String,
    organizer: ParticipantArg,
    #[serde(default)]
    attendees: Vec<ParticipantArg>,
    #[serde(default)]
    reminder_minutes: Option<i32>,
    /// 是否同时创建会议（默认 true·排期即建会议）。
    #[serde(default = "yes")]
    create_meeting: bool,
    #[serde(default)]
    meeting_room_id: Option<String>,
}

fn default_tz() -> String {
    "Asia/Shanghai".to_string()
}

fn yes() -> bool {
    true
}

/// event.reschedule 入参：取消旧会议 + 用新时间创建日历事件。
#[derive(Debug, Deserialize)]
struct RescheduleArgs {
    /// 要改期的会议 id（`mtg-...`）。
    meeting_id: String,
    /// 新开始时间（RFC3339）。
    new_start_time: String,
    /// 新结束时间（RFC3339）。
    new_end_time: String,
    #[serde(default)]
    new_location: Option<String>,
}

/// room.book 入参。
#[derive(Debug, Deserialize)]
struct RoomBookArgs {
    room_id: String,
    start_time: String,
    end_time: String,
    booker_principal_id: String,
    #[serde(default = "default_principal_type")]
    booker_principal_type: String,
    #[serde(default)]
    meeting_id: Option<String>,
}

fn default_principal_type() -> String {
    "person".to_string()
}

/// availability.query 入参（查会议室在时间窗的空闲）。
#[derive(Debug, Deserialize)]
struct AvailabilityQueryArgs {
    room_id: String,
    start_time: String,
    end_time: String,
}

/// meeting.checkin 入参。
#[derive(Debug, Deserialize)]
struct CheckinArgs {
    meeting_id: String,
    principal_id: String,
    #[serde(default = "default_principal_type")]
    principal_type: String,
    idempotency_key: String,
    #[serde(default = "default_method")]
    method: String,
}

fn default_method() -> String {
    "agent".to_string()
}

/// meeting.minutes 入参。
#[derive(Debug, Deserialize)]
struct MinutesArgs {
    meeting_id: String,
    /// 纪要文档 id（外部文档库·BookStack doc_id 指针）。
    minutes_doc_id: String,
    /// 纪要全文（用于规则提取 action item·可选；不传则只落 doc 指针）。
    #[serde(default)]
    minutes_text: Option<String>,
}

/// 参与人入参（`principal_id` + `principal_type`）。
#[derive(Debug, Deserialize)]
struct ParticipantArg {
    principal_id: String,
    #[serde(default = "default_principal_type")]
    principal_type: String,
}

impl From<ParticipantArg> for Participant {
    fn from(p: ParticipantArg) -> Self {
        Self {
            principal_id: p.principal_id,
            principal_type: p.principal_type,
        }
    }
}

// ── 辅助：解析 RFC3339 时间 ──────────────────────────────────────────

fn parse_dt(s: &str, field: &str) -> Result<DateTime<chrono::Utc>, OfficeDispatchError> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&chrono::Utc))
        .map_err(|e| {
            OfficeDispatchError::Validation(format!("{field} 时间格式无效（需 RFC3339）：{e}"))
        })
}

// ── 主 dispatch 函数 ─────────────────────────────────────────────────

/// office-calendar 统一 dispatch 入口。
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let store = CalendarStore::new(backend.pool().clone(), ctx);
    match cap_id {
        capability_ids::SCHEDULE_EVENT => event_schedule(args, store).await,
        capability_ids::RESCHEDULE_EVENT => event_reschedule(args, store).await,
        capability_ids::BOOK_ROOM => room_book(args, store).await,
        capability_ids::QUERY_AVAILABILITY => availability_query(args, store).await,
        capability_ids::CHECKIN => meeting_checkin(args, store).await,
        capability_ids::MINUTES => meeting_minutes(args, store).await,
        _ => Err(OfficeDispatchError::UnknownCapability(cap_id.to_string())),
    }
}

// ── 六能力实现 ────────────────────────────────────────────────────────

/// event.schedule：创建日历事件（可选同时创建会议）。
async fn event_schedule(
    args: serde_json::Value,
    store: CalendarStore,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: ScheduleArgs = serde_json::from_value(args)?;
    let start = parse_dt(&a.start_time, "start_time")?;
    let end = parse_dt(&a.end_time, "end_time")?;
    let organizer: Participant = a.organizer.into();
    let attendees: Vec<Participant> = a.attendees.into_iter().map(|p| p.into()).collect();
    let new_event = NewCalendarEvent {
        title: a.title.clone(),
        description: a.description,
        start_time: start,
        end_time: end,
        location: a.location,
        time_zone: a.time_zone,
        organizer: organizer.clone(),
        attendees: attendees.clone(),
        reminder_minutes: a.reminder_minutes,
    };
    let event = store
        .create_event(new_event)
        .await
        .map_err(|e| OfficeDispatchError::Store(format!("创建日历事件失败：{e}")))?;

    // 可选同时创建关联会议。
    let meeting = if a.create_meeting {
        let new_meeting = NewMeeting {
            title: a.title,
            calendar_event_id: Some(event.event_id.clone()),
            meeting_room_id: a.meeting_room_id,
            organizer,
            participants: attendees,
        };
        let m = store
            .create_meeting(new_meeting)
            .await
            .map_err(|e| OfficeDispatchError::Store(format!("创建会议失败：{e}")))?;
        Some(serde_json::json!({
            "meeting_id": m.meeting_id,
            "status": m.status.as_str(),
        }))
    } else {
        None
    };

    Ok(serde_json::json!({
        "event_id": event.event_id,
        "title": event.title,
        "start_time": event.start_time,
        "end_time": event.end_time,
        "meeting": meeting,
    }))
}

/// event.reschedule：改期——取消旧会议 + 创建新日历事件。
///
/// CalendarStore 无专用 reschedule 方法：先对旧会议 transition → Canceled，
/// 再 create_event（新时间）。这是正确终态设计（取消不删数据·新建新记录）。
async fn event_reschedule(
    args: serde_json::Value,
    store: CalendarStore,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: RescheduleArgs = serde_json::from_value(args)?;
    let new_start = parse_dt(&a.new_start_time, "new_start_time")?;
    let new_end = parse_dt(&a.new_end_time, "new_end_time")?;
    // a.new_location: 可选·新地点。

    // 1. 读旧会议（取标题/与会人/会议室）。
    let old_meeting = store
        .get_meeting(&a.meeting_id)
        .await
        .map_err(|e| OfficeDispatchError::Store(format!("读旧会议失败：{e}")))?;

    // 2. 取消旧会议（Scheduled/Started → Canceled）。
    if !old_meeting.status.is_terminal() {
        store
            .transition_meeting(&a.meeting_id, MeetingStatus::Canceled)
            .await
            .map_err(|e| OfficeDispatchError::Store(format!("取消旧会议失败：{e}")))?;
    }

    // 3. 创建新日历事件（沿用旧时区 / 地点 / 参与人）。
    let new_event = NewCalendarEvent {
        title: old_meeting.title.clone(),
        description: None,
        start_time: new_start,
        end_time: new_end,
        location: a.new_location,
        time_zone: "Asia/Shanghai".to_string(),
        organizer: old_meeting.organizer.clone(),
        attendees: old_meeting.participants.clone(),
        reminder_minutes: None,
    };
    let event = store
        .create_event(new_event)
        .await
        .map_err(|e| OfficeDispatchError::Store(format!("创建改期事件失败：{e}")))?;

    // 4. 创建新会议（绑新日历事件）。
    let new_meeting_input = NewMeeting {
        title: old_meeting.title,
        calendar_event_id: Some(event.event_id.clone()),
        meeting_room_id: old_meeting.meeting_room_id,
        organizer: old_meeting.organizer,
        participants: old_meeting.participants,
    };
    let new_meeting = store
        .create_meeting(new_meeting_input)
        .await
        .map_err(|e| OfficeDispatchError::Store(format!("创建改期会议失败：{e}")))?;

    Ok(serde_json::json!({
        "cancelled_meeting_id": a.meeting_id,
        "new_event_id": event.event_id,
        "new_meeting_id": new_meeting.meeting_id,
        "new_start_time": new_start,
        "new_end_time": new_end,
    }))
}

/// room.book：预订会议室（advisory-lock + 锁内重查防 TOCTOU）。
async fn room_book(
    args: serde_json::Value,
    store: CalendarStore,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: RoomBookArgs = serde_json::from_value(args)?;
    let start = parse_dt(&a.start_time, "start_time")?;
    let end = parse_dt(&a.end_time, "end_time")?;
    let new_booking = NewRoomBooking {
        room_id: a.room_id,
        meeting_id: a.meeting_id,
        booker_principal_id: a.booker_principal_id,
        booker_principal_type: a.booker_principal_type,
        start_time: start,
        end_time: end,
    };
    let outcome = store
        .create_room_booking(new_booking)
        .await
        .map_err(|e| OfficeDispatchError::Store(format!("预订会议室失败：{e}")))?;
    match outcome {
        BookingOutcome::Booked(booking) => Ok(serde_json::json!({
            "booked": true,
            "booking_id": booking.booking_id,
            "room_id": booking.room_id,
            "start_time": booking.start_time,
            "end_time": booking.end_time,
            "status": booking.status.as_str(),
        })),
        BookingOutcome::Conflict(conflicts) => {
            // 冲突不是系统错误，返回 RequiresHumanApproval 让调用方决策。
            Err(OfficeDispatchError::RequiresHumanApproval(serde_json::json!({
                "decision": "conflict",
                "conflict_count": conflicts.len(),
                "conflicts": conflicts.iter().map(|b| serde_json::json!({
                    "booking_id": b.booking_id,
                    "start_time": b.start_time,
                    "end_time": b.end_time,
                    "status": b.status.as_str(),
                })).collect::<Vec<_>>(),
            })))
        }
    }
}

/// availability.query：查会议室在时间窗的空闲（只读·返回 active 冲突预订列表）。
async fn availability_query(
    args: serde_json::Value,
    store: CalendarStore,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: AvailabilityQueryArgs = serde_json::from_value(args)?;
    let start = parse_dt(&a.start_time, "start_time")?;
    let end = parse_dt(&a.end_time, "end_time")?;
    let conflicts = store
        .meeting_room_availability(&a.room_id, start, end)
        .await
        .map_err(|e| OfficeDispatchError::Store(format!("查询会议室可用性失败：{e}")))?;
    Ok(serde_json::json!({
        "room_id": a.room_id,
        "available": conflicts.is_empty(),
        "conflict_count": conflicts.len(),
        "conflicts": conflicts.iter().map(|b| serde_json::json!({
            "booking_id": b.booking_id,
            "start_time": b.start_time,
            "end_time": b.end_time,
            "status": b.status.as_str(),
        })).collect::<Vec<_>>(),
    }))
}

/// meeting.checkin：会议签到（幂等·ON CONFLICT DO NOTHING）。
async fn meeting_checkin(
    args: serde_json::Value,
    store: CalendarStore,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: CheckinArgs = serde_json::from_value(args)?;
    let outcome = store
        .checkin_meeting(
            &a.meeting_id,
            &a.principal_id,
            &a.principal_type,
            &a.idempotency_key,
            &a.method,
        )
        .await
        .map_err(|e| OfficeDispatchError::Store(format!("签到失败：{e}")))?;
    use crate::CheckinOutcome;
    Ok(serde_json::json!({
        "meeting_id": a.meeting_id,
        "principal_id": a.principal_id,
        "outcome": match outcome {
            CheckinOutcome::Recorded => "recorded",
            CheckinOutcome::AlreadyCheckedIn => "already_checked_in",
        },
    }))
}

/// meeting.minutes：落纪要 doc 指针 + 提取 action item。
async fn meeting_minutes(
    args: serde_json::Value,
    store: CalendarStore,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: MinutesArgs = serde_json::from_value(args)?;

    // 落纪要 doc 指针（指向外部文档库 BookStack）。
    store
        .set_minutes_doc(&a.meeting_id, &a.minutes_doc_id)
        .await
        .map_err(|e| OfficeDispatchError::Store(format!("落纪要 doc 指针失败：{e}")))?;

    // 若传了纪要全文则提取 action item 并落库。
    let action_items = if let Some(text) = &a.minutes_text {
        let tasks = store
            .extract_tasks_from_minutes(&a.meeting_id, text)
            .await
            .map_err(|e| OfficeDispatchError::Store(format!("提取纪要任务失败：{e}")))?;
        tasks
            .into_iter()
            .map(|t| {
                serde_json::json!({
                    "task_id": t.task_id,
                    "title": t.title,
                    "assignee": t.assignee,
                    "due_date": t.due_date,
                })
            })
            .collect::<Vec<_>>()
    } else {
        vec![]
    };

    Ok(serde_json::json!({
        "meeting_id": a.meeting_id,
        "minutes_doc_id": a.minutes_doc_id,
        "extracted_action_items": action_items,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_ctx() -> InstanceContext {
        InstanceContext::new("org-test", "inst-1").unwrap()
    }

    fn make_backend() -> OfficePgBackend {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
            .expect("lazy pool");
        OfficePgBackend::from_pool(pool)
    }

    #[tokio::test]
    async fn unknown_capability_returns_error() {
        let ctx = make_ctx();
        let backend = make_backend();
        let err = dispatch("office.calendar.bogus", json!({}), &ctx, &backend)
            .await
            .unwrap_err();
        assert!(matches!(err, OfficeDispatchError::UnknownCapability(_)));
    }

    #[tokio::test]
    async fn schedule_with_invalid_time_returns_validation() {
        let ctx = make_ctx();
        let backend = make_backend();
        let err = dispatch(
            capability_ids::SCHEDULE_EVENT,
            json!({
                "title": "测试会议",
                "start_time": "not-a-date",
                "end_time": "2026-06-15T10:00:00Z",
                "organizer": { "principal_id": "person:test" },
            }),
            &ctx,
            &backend,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, OfficeDispatchError::Validation(_)));
    }

    #[tokio::test]
    async fn room_book_with_invalid_time_returns_validation() {
        let ctx = make_ctx();
        let backend = make_backend();
        let err = dispatch(
            capability_ids::BOOK_ROOM,
            json!({
                "room_id": "room-1",
                "start_time": "bad",
                "end_time": "2026-06-15T10:00:00Z",
                "booker_principal_id": "person:test",
            }),
            &ctx,
            &backend,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, OfficeDispatchError::Validation(_)));
    }
}
