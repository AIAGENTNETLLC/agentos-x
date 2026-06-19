-- AgentOS X 办公套件 · 日历会议（A-13）· calendar schema。
-- 从 EOS migration 0020/0033/0055/0076/0077/0079 提取重塑单租户：删多租户 org 外壳，
-- organization_id 来自 InstanceContext 实例级常量（不做跨租户 WHERE 过滤）。
-- 独立 schema·按本 crate 独立编号·不与 EOS 126 migration 混（施工方案 §4）。
-- 首启幂等自建（CREATE ... IF NOT EXISTS·空库出厂零数据）。
-- 前缀位数 4 位统一（sqlx 铁律·后续 migration 续 0002_… 保持位数）。
-- ⚠️ 本文件内容与 src/schema.rs::create_statements() 手工保持一致（单一事实源）。

CREATE SCHEMA IF NOT EXISTS calendar;

-- 日历事件：一个日程条目。
CREATE TABLE IF NOT EXISTS calendar.calendar_events (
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
    -- 与会人（人 / agent 对等）以 JSONB 存（对齐 EOS）。
    attendees                JSONB NOT NULL DEFAULT '[]'::jsonb,
    reminder_minutes         INTEGER,
    -- 关联会议（事件由会议生成时非空·重塑 0055 linked_meeting_id）。
    linked_meeting_id        TEXT,
    created_at               TIMESTAMPTZ NOT NULL,
    updated_at               TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS calendar_events_time_range_idx
    ON calendar.calendar_events (organization_id, start_time, end_time);

-- 会议室。
CREATE TABLE IF NOT EXISTS calendar.meeting_rooms (
    room_id          TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL,
    name             TEXT NOT NULL,
    capacity         INTEGER NOT NULL DEFAULT 1,
    location         TEXT,
    created_at       TIMESTAMPTZ NOT NULL,
    updated_at       TIMESTAMPTZ NOT NULL,
    UNIQUE (organization_id, name)
);

-- 会议：可绑定日历事件 + 会议室。状态机 scheduled→started→ended，可 canceled。
CREATE TABLE IF NOT EXISTS calendar.meetings (
    meeting_id               TEXT PRIMARY KEY,
    organization_id          TEXT NOT NULL,
    title                    TEXT NOT NULL,
    calendar_event_id        TEXT REFERENCES calendar.calendar_events(event_id) ON DELETE SET NULL,
    meeting_room_id          TEXT REFERENCES calendar.meeting_rooms(room_id) ON DELETE SET NULL,
    status                   TEXT NOT NULL DEFAULT 'scheduled',
    organizer_principal_id   TEXT NOT NULL,
    organizer_principal_type TEXT NOT NULL,
    participants             JSONB NOT NULL DEFAULT '[]'::jsonb,
    checkin_count            INTEGER NOT NULL DEFAULT 0,
    minutes_doc_id           TEXT,
    -- 从纪要提取出的 task id 列表（重塑 0077）。
    extracted_task_ids       JSONB NOT NULL DEFAULT '[]'::jsonb,
    started_at               TIMESTAMPTZ,
    ended_at                 TIMESTAMPTZ,
    created_at               TIMESTAMPTZ NOT NULL,
    updated_at               TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS meetings_org_status_idx
    ON calendar.meetings (organization_id, status, created_at DESC);

-- 会议室预订：冲突检测主表。半开重叠 (start < $end AND end > $start) + status active 过滤。
CREATE TABLE IF NOT EXISTS calendar.meeting_room_bookings (
    booking_id            TEXT PRIMARY KEY,
    organization_id       TEXT NOT NULL,
    room_id               TEXT NOT NULL REFERENCES calendar.meeting_rooms(room_id) ON DELETE CASCADE,
    meeting_id            TEXT REFERENCES calendar.meetings(meeting_id) ON DELETE SET NULL,
    booker_principal_id   TEXT NOT NULL,
    booker_principal_type TEXT NOT NULL,
    start_time            TIMESTAMPTZ NOT NULL,
    end_time              TIMESTAMPTZ NOT NULL,
    -- pending / confirmed（active·参与冲突判定）/ canceled（不参与）。
    status                TEXT NOT NULL DEFAULT 'pending',
    created_at            TIMESTAMPTZ NOT NULL,
    updated_at            TIMESTAMPTZ NOT NULL
);

-- 冲突检测复合索引（重塑 0076·覆盖 WHERE org+room+status+时间范围）。
CREATE INDEX IF NOT EXISTS meeting_room_bookings_conflict_idx
    ON calendar.meeting_room_bookings (organization_id, room_id, status, start_time, end_time);

-- 会议签到：幂等双约束（同会议同 principal 一次·idempotency_key 防重放）。重塑 0033。
CREATE TABLE IF NOT EXISTS calendar.meeting_checkins (
    checkin_id       TEXT PRIMARY KEY,
    meeting_id       TEXT NOT NULL REFERENCES calendar.meetings(meeting_id) ON DELETE CASCADE,
    organization_id  TEXT NOT NULL,
    principal_id     TEXT NOT NULL,
    principal_type   TEXT NOT NULL,
    idempotency_key  TEXT NOT NULL,
    method           TEXT NOT NULL DEFAULT 'manual',
    checked_in_at    TIMESTAMPTZ NOT NULL,
    UNIQUE (meeting_id, principal_id),
    UNIQUE (meeting_id, idempotency_key)
);

-- 会议纪要提取任务：extracted_task_ids 的落地表（重塑 0077）。
CREATE TABLE IF NOT EXISTS calendar.meeting_tasks (
    task_id          TEXT PRIMARY KEY,
    meeting_id       TEXT NOT NULL REFERENCES calendar.meetings(meeting_id) ON DELETE CASCADE,
    organization_id  TEXT NOT NULL,
    title            TEXT NOT NULL,
    assignee         TEXT,
    due_date         DATE,
    created_at       TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS meeting_tasks_meeting_idx
    ON calendar.meeting_tasks (organization_id, meeting_id, created_at);

-- 协作 session 桩表（重塑 0079·本批次只建表不实现链路·见 collaboration.rs RISK）。
CREATE TABLE IF NOT EXISTS calendar.meeting_collaboration_sessions (
    session_id            TEXT PRIMARY KEY,
    meeting_id            TEXT NOT NULL REFERENCES calendar.meetings(meeting_id) ON DELETE CASCADE,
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
);
