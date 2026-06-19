//! 审批能力注册（让 agent 开机即自知"我能发起 / 审批 / 转审 / 加签 / 催办"）。
//!
//! 复用 office-suite-core 的 [`office_suite_core::OfficeCapabilityRegistry`]。
//! 审批是流程治理本体·能力本身不强制再套审批门（避免审批的审批死循环）；
//! 真正受治理的是被审批的业务动作（财税开票等·由各业务 crate 标 approval_required）。

/// 审批能力 id。
pub mod capability_ids {
    /// 发起审批（按模板创建审批实例）。
    pub const SUBMIT: &str = "office.approval.submit";
    /// 决策当前步（通过 / 拒绝）。
    pub const DECIDE: &str = "office.approval.decide";
    /// 转审（把当前步转给他人）。
    pub const TRANSFER: &str = "office.approval.transfer";
    /// 加签（在当前步后插入审批人）。
    pub const ADD_SIGN: &str = "office.approval.add_sign";
    /// 撤回（发起人撤回在途审批）。
    pub const WITHDRAW: &str = "office.approval.withdraw";
    /// 催办（提醒当前审批人尽快处理）。
    pub const REMIND: &str = "office.approval.remind";
    /// 管理审批模板（建 / 改 / 归档 / 恢复版本）。
    pub const MANAGE_TEMPLATE: &str = "office.approval.manage_template";
}

/// 把审批能力注册进办公能力目录。
pub fn register_approval_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    let cat = OfficeCapabilityCategory::Approval;
    registry.register(OfficeCapability::new(
        capability_ids::SUBMIT,
        cat,
        "发起审批：按模板创建一条审批实例并进入第一步",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::DECIDE,
        cat,
        "审批决策：对当前步通过或拒绝（会签/或签按模式聚合推进）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::TRANSFER,
        cat,
        "转审：把当前步转交给另一名审批人",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::ADD_SIGN,
        cat,
        "加签：在当前步后插入一名顺签审批人",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::WITHDRAW,
        cat,
        "撤回：发起人撤回在途审批并取消未决步骤",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::REMIND,
        cat,
        "催办：提醒当前审批人尽快处理",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MANAGE_TEMPLATE,
        cat,
        "审批模板管理：创建 / 修改 / 归档 / 恢复版本",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_approval_capabilities_into_registry() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_approval_capabilities(&mut reg).unwrap();
        assert_eq!(reg.len(), 7);
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::Approval)
                .len(),
            7
        );
        // 审批能力本身不强制审批门
        assert!(!reg.get(capability_ids::DECIDE).unwrap().approval_required);
    }
}
