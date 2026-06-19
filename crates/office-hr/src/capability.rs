//! HR 能力注册（让 agent 开机即自知"我能管部门/员工/考勤/请假/异动"）。
//!
//! 复用 office-suite-core 的 [`office_suite_core::OfficeCapabilityRegistry`]。
//! HR 多数动作不强制审批门（建部门/打卡/查档案是内部操作）；
//! 请假裁决 / 异动裁决是决议类动作，标 approval_required 提示上层接审批流（office-approval）。

/// HR 能力 id。
pub mod capability_ids {
    /// 建/移动部门（闭包表防环）。
    pub const DEPARTMENT_MANAGE: &str = "office.hr.department.manage";
    /// 管岗位 / 汇报线。
    pub const POSITION_MANAGE: &str = "office.hr.position.manage";
    /// 管员工档案。
    pub const EMPLOYEE_MANAGE: &str = "office.hr.employee.manage";
    /// 考勤打卡 / 查询。
    pub const ATTENDANCE_RECORD: &str = "office.hr.attendance.record";
    /// 提交请假申请。
    pub const LEAVE_SUBMIT: &str = "office.hr.leave.submit";
    /// 裁决请假（决议·需审批门）。
    pub const LEAVE_DECIDE: &str = "office.hr.leave.decide";
    /// 裁决入离职/异动（决议·需审批门）。
    pub const LIFECYCLE_DECIDE: &str = "office.hr.lifecycle.decide";
}

/// 把 HR 能力注册进办公能力目录。
pub fn register_hr_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    let cat = OfficeCapabilityCategory::Hr;
    registry.register(OfficeCapability::new(
        capability_ids::DEPARTMENT_MANAGE,
        cat,
        "部门：建/移动部门（闭包表·祖先后代查询·移动防环）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::POSITION_MANAGE,
        cat,
        "岗位/汇报线：建岗位、设员工汇报关系",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::EMPLOYEE_MANAGE,
        cat,
        "员工档案：建档、查部门员工",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::ATTENDANCE_RECORD,
        cat,
        "考勤：打卡、查区间考勤",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::LEAVE_SUBMIT,
        cat,
        "请假：提交请假申请",
    ))?;
    registry.register(
        OfficeCapability::new(
            capability_ids::LEAVE_DECIDE,
            cat,
            "请假裁决：批准/驳回（决议·接审批流）",
        )
        .with_approval_required(),
    )?;
    registry.register(
        OfficeCapability::new(
            capability_ids::LIFECYCLE_DECIDE,
            cat,
            "入离职/异动裁决：批准/驳回（决议·接审批流·approved 回写档案）",
        )
        .with_approval_required(),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_hr_capabilities_into_registry() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_hr_capabilities(&mut reg).unwrap();
        assert_eq!(reg.len(), 7);
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::Hr)
                .len(),
            7
        );
        // 决议类能力标审批门。
        assert!(reg.get(capability_ids::LEAVE_DECIDE).unwrap().approval_required);
        assert!(reg.get(capability_ids::LIFECYCLE_DECIDE).unwrap().approval_required);
        // 内部操作不强制审批门。
        assert!(!reg.get(capability_ids::DEPARTMENT_MANAGE).unwrap().approval_required);
        assert!(!reg.get(capability_ids::ATTENDANCE_RECORD).unwrap().approval_required);
    }
}
