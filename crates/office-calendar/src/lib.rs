//! office-calendar — AgentOS X 办公套件 · 日历会议（A-13）。
//!
//! 从 EOS control-plane 提取重塑**单租户**日历会议域：日历事件 + 会议（参与人/会议室）
//! + **会议室冲突检测算法**（时间重叠·半开区间）+ 签到 + 纪要（可提取 task）。
//! 删多租户 `organization_id` WHERE 外壳——组织号退化为 [`office_suite_core::InstanceContext`]
//! 实例级常量；复用内置 PG（`sqlx::query` 运行时检查·禁 `query!` 宏·对齐 pg_embedded）。
//!
//! # 提取源（只读·EOS 多租户 SaaS·未生产验证）
//! - migration 0020 `enterprise_calendar_events` / `enterprise_meetings` / `enterprise_meeting_rooms`
//!   / `enterprise_meeting_room_bookings`
//! - migration 0033 `enterprise_meeting_checkins`（幂等签到）
//! - migration 0055 schedule closure（time_zone / linked_meeting_id 字段）
//! - migration 0076 会议室冲突检测复合索引
//! - migration 0077 `extracted_task_ids`（纪要任务提取）
//! - migration 0078 准入策略（admission·**本批次未重塑**·见 RISK）
//! - migration 0079 协作 session（**本批次只建桩表 + 类型**·见 [`collaboration`] RISK）
//! - `persistence.rs::meeting_room_availability` / `create_meeting_room_booking`
//!   的半开重叠谓词 `start_time < $end AND end_time > $start` + active 过滤 + advisory-lock 重查。
//!
//! # 模块
//! - [`conflict`]：会议室冲突检测算法（纯 Rust·半开区间重叠·可脱库单测·核心算法）。
//! - [`calendar`]：日历事件 + 会议领域类型 / 状态机 / CRUD + [`calendar::CalendarStore`]。
//! - [`room`]：会议室 + 预订 + DB 层冲突检测（advisory-lock + 锁内重查·防 TOCTOU）。
//! - [`checkin`]：会议签到（幂等·ON CONFLICT DO NOTHING + 递增 checkin_count）。
//! - [`minutes`]：纪要 doc 指针 + action item 提取（确定性规则版·真实 NLP/LLM 抽取后置·见 RISK）。
//! - [`schema`]：calendar schema DDL（ensure_schema 与 migration 单一事实源）。
//! - [`collaboration`]：协作 session（🟡 STUB + RISK·真实 provider 链路未实现）。
//!
//! # 重塑可能丢的语义（诚实标注）
//! - EOS 源未生产验证（迁移自多租户 SaaS·桩态）。
//! - 准入策略（migration 0078 waiting_room / admission）**未重塑**——AgentOS X 单机内网默认全员可入，
//!   等待室/准入审批是后续批次（若产品需要）。
//! - 协作 session 仅桩表 + 类型，无 provider 对接 / artifact / evidence 链（见 [`collaboration`]）。
//! - 纪要任务提取是**确定性规则版**（行级标记扫描），非 LLM 语义抽取；真实抽取后置。
//! - 重复性日程（recurrence_rule）字段在 EOS 0055 存在，本批次未建模展开逻辑。

pub mod calendar;
pub mod capability;
pub mod checkin;
pub mod collaboration;
pub mod conflict;
pub mod dispatch;
pub use dispatch::dispatch;
pub mod minutes;
pub mod room;
pub mod schema;

pub use capability::register_calendar_capabilities;
pub use calendar::{
    CalendarError, CalendarEvent, CalendarStore, Meeting, MeetingStatus, NewCalendarEvent,
    NewMeeting, Participant, CALENDAR_SCHEMA,
};
pub use checkin::{CheckinOutcome, MeetingCheckin};
pub use collaboration::{CollaborationKind, CollaborationSession};
pub use conflict::{find_conflicts, is_available, TimeRange, TimeRangeError};
pub use minutes::{extract_action_items, ExtractedActionItem, MeetingTask};
pub use room::{BookingOutcome, BookingStatus, MeetingRoom, NewRoomBooking, RoomBooking};
pub use schema::create_statements;
