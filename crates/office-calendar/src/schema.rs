//! calendar schema DDL（首启幂等自建·与 migrations/0001 一字一句对应）。
//!
//! 单一事实源：[`create_statements`] 返回的 SQL 语句序列即 `ensure_schema` 执行内容，
//! 也是 `migrations/0001_calendar_schema.sql` 的内容来源（手工保持一致·sqlx 前缀 4 位铁律）。
//! 全部 `IF NOT EXISTS` 幂等，空库出厂零数据（施工方案 §4）。

use crate::calendar::CALENDAR_SCHEMA;

/// 返回建 calendar schema + 全部表 + 索引的语句序列（按依赖顺序）。
pub fn create_statements() -> Vec<String> {
    let s = CALENDAR_SCHEMA;
    vec![
        format!("CREATE SCHEMA IF NOT EXISTS {s}"),
        // 日历事件。
        format!(
            "CREATE TABLE IF NOT EXISTS {s}.calendar_events (
                event_id                 TEXT PRIMARY KEY,
                organization_id          TEXT NOT NULL,
                title                    TEXT NOT NULL,
                description              TEXT,
                start_time               TIMESTAMPTZ NOT NULL,
                end_time                 TIMESTAMPTZ NOT NULL,
                location                 TEXT,
                time_zone                TEXT NOT NULL DEFAULT 'UTC',
                organizer_principal_id   TEXT NOT NULL,
                organizer_principal_type TEXT NOT NULL,
                attendees                JSONB NOT NULL DEFAULT '[]'::jsonb,
                reminder_minutes         INTEGER,
                linked_meeting_id        TEXT,
                created_at               TIMESTAMPTZ NOT NULL,
                updated_at               TIMESTAMPTZ NOT NULL
            )"
        ),
        format!(
            "CREATE INDEX IF NOT EXISTS calendar_events_time_range_idx
             ON {s}.calendar_events (organization_id, start_time, end_time)"
        ),
        // 会议室。
        format!(
            "CREATE TABLE IF NOT EXISTS {s}.meeting_rooms (
                room_id          TEXT PRIMARY KEY,
                organization_id  TEXT NOT NULL,
                name             TEXT NOT NULL,
                capacity         INTEGER NOT NULL DEFAULT 1,
                location         TEXT,
                created_at       TIMESTAMPTZ NOT NULL,
                updated_at       TIMESTAMPTZ NOT NULL,
                UNIQUE (organization_id, name)
            )"
        ),
        // 会议。
        format!(
            "CREATE TABLE IF NOT EXISTS {s}.meetings (
                meeting_id               TEXT PRIMARY KEY,
                organization_id          TEXT NOT NULL,
                title                    TEXT NOT NULL,
                calendar_event_id        TEXT REFERENCES {s}.calendar_events(event_id) ON DELETE SET NULL,
                meeting_room_id          TEXT REFERENCES {s}.meeting_rooms(room_id) ON DELETE SET NULL,
                status                   TEXT NOT NULL DEFAULT 'scheduled',
                organizer_principal_id   TEXT NOT NULL,
                organizer_principal_type TEXT NOT NULL,
                participants             JSONB NOT NULL DEFAULT '[]'::jsonb,
                checkin_count            INTEGER NOT NULL DEFAULT 0,
                minutes_doc_id           TEXT,
                extracted_task_ids       JSONB NOT NULL DEFAULT '[]'::jsonb,
                started_at               TIMESTAMPTZ,
                ended_at                 TIMESTAMPTZ,
                created_at               TIMESTAMPTZ NOT NULL,
                updated_at               TIMESTAMPTZ NOT NULL
            )"
        ),
        format!(
            "CREATE INDEX IF NOT EXISTS meetings_org_status_idx
             ON {s}.meetings (organization_id, status, created_at DESC)"
        ),
        // 会议室预订（冲突检测主表·半开重叠 + status 过滤·见 room.rs）。
        format!(
            "CREATE TABLE IF NOT EXISTS {s}.meeting_room_bookings (
                booking_id            TEXT PRIMARY KEY,
                organization_id       TEXT NOT NULL,
                room_id               TEXT NOT NULL REFERENCES {s}.meeting_rooms(room_id) ON DELETE CASCADE,
                meeting_id            TEXT REFERENCES {s}.meetings(meeting_id) ON DELETE SET NULL,
                booker_principal_id   TEXT NOT NULL,
                booker_principal_type TEXT NOT NULL,
                start_time            TIMESTAMPTZ NOT NULL,
                end_time              TIMESTAMPTZ NOT NULL,
                status                TEXT NOT NULL DEFAULT 'pending',
                created_at            TIMESTAMPTZ NOT NULL,
                updated_at            TIMESTAMPTZ NOT NULL
            )"
        ),
        // 冲突检测复合索引（重塑 migration 0076·覆盖 WHERE org+room+status+时间范围）。
        format!(
            "CREATE INDEX IF NOT EXISTS meeting_room_bookings_conflict_idx
             ON {s}.meeting_room_bookings (organization_id, room_id, status, start_time, end_time)"
        ),
        // 会议签到（幂等·UNIQUE 双约束·重塑 migration 0033）。
        format!(
            "CREATE TABLE IF NOT EXISTS {s}.meeting_checkins (
                checkin_id       TEXT PRIMARY KEY,
                meeting_id       TEXT NOT NULL REFERENCES {s}.meetings(meeting_id) ON DELETE CASCADE,
                organization_id  TEXT NOT NULL,
                principal_id     TEXT NOT NULL,
                principal_type   TEXT NOT NULL,
                idempotency_key  TEXT NOT NULL,
                method           TEXT NOT NULL DEFAULT 'manual',
                checked_in_at    TIMESTAMPTZ NOT NULL,
                UNIQUE (meeting_id, principal_id),
                UNIQUE (meeting_id, idempotency_key)
            )"
        ),
        // 会议纪要提取任务（重塑 migration 0077 extracted_task_ids 的落地表）。
        format!(
            "CREATE TABLE IF NOT EXISTS {s}.meeting_tasks (
                task_id          TEXT PRIMARY KEY,
                meeting_id       TEXT NOT NULL REFERENCES {s}.meetings(meeting_id) ON DELETE CASCADE,
                organization_id  TEXT NOT NULL,
                title            TEXT NOT NULL,
                assignee         TEXT,
                due_date         DATE,
                created_at       TIMESTAMPTZ NOT NULL
            )"
        ),
        format!(
            "CREATE INDEX IF NOT EXISTS meeting_tasks_meeting_idx
             ON {s}.meeting_tasks (organization_id, meeting_id, created_at)"
        ),
        // 协作 session 桩表（重塑 migration 0079·本批次只建表不实现链路·见 collaboration.rs RISK）。
        format!(
            "CREATE TABLE IF NOT EXISTS {s}.meeting_collaboration_sessions (
                session_id            TEXT PRIMARY KEY,
                meeting_id            TEXT NOT NULL REFERENCES {s}.meetings(meeting_id) ON DELETE CASCADE,
                organization_id       TEXT NOT NULL,
                kind                  TEXT NOT NULL,
                status                TEXT NOT NULL DEFAULT 'active',
                provider              TEXT NOT NULL,
                provider_session_id   TEXT,
                artifact_url          TEXT,
                started_at            TIMESTAMPTZ NOT NULL,
                completed_at          TIMESTAMPTZ,
                created_at            TIMESTAMPTZ NOT NULL,
                updated_at            TIMESTAMPTZ NOT NULL
            )"
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_reference_calendar_schema() {
        let stmts = create_statements();
        assert!(stmts[0].contains("CREATE SCHEMA IF NOT EXISTS calendar"));
        // 所有表都建在 calendar schema 下（不漏 schema 前缀）。
        assert!(stmts.iter().any(|s| s.contains("calendar.meeting_room_bookings")));
        assert!(stmts.iter().any(|s| s.contains("calendar.meeting_tasks")));
        // 全部幂等。
        assert!(stmts.iter().all(|s| s.contains("IF NOT EXISTS")));
    }
}
