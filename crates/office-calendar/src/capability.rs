//! office-calendar 办公能力注册（agent 自知日历会议能力）。
//!
//! 范式对齐其余 office-* 模块（approval / hr / mail …）：向 [`office_suite_core::OfficeCapabilityRegistry`]
//! 注册本模块的能力描述符，agent 启动即可枚举自知"我能建日程 / 订会议室 / 出纪要 / 签到"。
//! 具体 handler / 安全门由调用执行层接（本模块只声明 agent 可见的动作集）。

/// 本模块稳定能力 id（snake_case·写审计 / 注册 key 用·改名会断链）。
pub mod capability_ids {
    /// 创建日历事件 / 排会议。
    pub const SCHEDULE_EVENT: &str = "office.calendar.event.schedule";
    /// 改期 / 取消事件。
    pub const RESCHEDULE_EVENT: &str = "office.calendar.event.reschedule";
    /// 预订会议室（带冲突检测）。
    pub const BOOK_ROOM: &str = "office.calendar.room.book";
    /// 查询时段 / 会议室空闲（只读）。
    pub const QUERY_AVAILABILITY: &str = "office.calendar.availability.query";
    /// 会议签到。
    pub const CHECKIN: &str = "office.calendar.meeting.checkin";
    /// 出会议纪要 + 抽取行动项。
    pub const MINUTES: &str = "office.calendar.meeting.minutes";
}

/// 向注册表登记日历会议能力（agent 自知用）。
pub fn register_calendar_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    let cat = OfficeCapabilityCategory::Calendar;
    registry.register(OfficeCapability::new(
        capability_ids::SCHEDULE_EVENT,
        cat,
        "排日程：创建日历事件 / 会议并邀请参与人",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::RESCHEDULE_EVENT,
        cat,
        "改期：调整或取消已排日程 / 会议",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::BOOK_ROOM,
        cat,
        "订会议室：在指定时段预订会议室（冲突检测）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::QUERY_AVAILABILITY,
        cat,
        "查空闲：查询参与人时段 / 会议室是否空闲",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::CHECKIN,
        cat,
        "会议签到：记录参会人到场",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MINUTES,
        cat,
        "会议纪要：生成纪要并抽取行动项任务",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_calendar_capabilities() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_calendar_capabilities(&mut reg).unwrap();
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::Calendar)
                .len(),
            6
        );
        assert!(reg.get(capability_ids::BOOK_ROOM).is_some());
    }
}
