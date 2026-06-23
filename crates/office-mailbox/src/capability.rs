//! 邮箱申请能力注册（让 agent 开机即自知"我能申请邮箱 / 审批 / 驳回 / 查申请 / 查已开通账号"）。
//!
//! 复用 office-suite-core 的 [`office_suite_core::OfficeCapabilityRegistry`]。
//! 读类（query）不门；写类一般不门，除非批准——
//! `request.approve`（批准触发 provision·开账号是高影响动作）标 approval_required（需人工点头）。

/// 邮箱申请能力 id。
pub mod capability_ids {
    /// 申请邮箱账号（写·起 pending）。
    pub const REQUEST_CREATE: &str = "office.mailbox.request.create";
    /// 批准申请（写·批准触发 provision·需审批门）。
    pub const REQUEST_APPROVE: &str = "office.mailbox.request.approve";
    /// 驳回申请（写）。
    pub const REQUEST_REJECT: &str = "office.mailbox.request.reject";
    /// 查申请（读）。
    pub const REQUEST_QUERY: &str = "office.mailbox.request.query";
    /// 查已开通账号（读）。
    pub const ACCOUNT_QUERY: &str = "office.mailbox.account.query";
}

/// 把邮箱申请能力注册进办公能力目录。
pub fn register_mailbox_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    let cat = OfficeCapabilityCategory::Mailbox;
    registry.register(OfficeCapability::new(
        capability_ids::REQUEST_CREATE,
        cat,
        "邮箱：提申请（pending·desired_address + purpose）",
    ))?;
    registry.register(
        OfficeCapability::new(
            capability_ids::REQUEST_APPROVE,
            cat,
            "邮箱：批准申请（→ approved·触发 MAIL provision 待对接·需人工点头）",
        )
        .with_approval_required(),
    )?;
    registry.register(OfficeCapability::new(
        capability_ids::REQUEST_REJECT,
        cat,
        "邮箱：驳回申请（→ rejected 终态）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::REQUEST_QUERY,
        cat,
        "邮箱：查 / 列申请单（按状态）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::ACCOUNT_QUERY,
        cat,
        "邮箱：查已开通账号（provisioned）",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_mailbox_capabilities_into_registry() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_mailbox_capabilities(&mut reg).unwrap();
        assert_eq!(reg.len(), 5);
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::Mailbox)
                .len(),
            5
        );
        // 批准触发开账号·标审批门。
        assert!(reg.get(capability_ids::REQUEST_APPROVE).unwrap().approval_required);
        // 读 / 普通写不强制审批门。
        assert!(!reg.get(capability_ids::REQUEST_CREATE).unwrap().approval_required);
        assert!(!reg.get(capability_ids::REQUEST_REJECT).unwrap().approval_required);
        assert!(!reg.get(capability_ids::REQUEST_QUERY).unwrap().approval_required);
        assert!(!reg.get(capability_ids::ACCOUNT_QUERY).unwrap().approval_required);
    }
}
