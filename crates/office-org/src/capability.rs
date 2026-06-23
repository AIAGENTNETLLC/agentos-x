//! 组织成员能力注册（让 agent 开机即自知"我能加/改/移除/查/列组织成员"）。
//!
//! 复用 office-suite-core 的 [`office_suite_core::OfficeCapabilityRegistry`]。
//! 读类（query/list）不门；写类（add/update/remove）不强制审批门——
//! 成员目录是行政名册，非高风险动作（credentials 归树根·不在本域）。

/// 组织成员能力 id。
pub mod capability_ids {
    /// 加成员（写）。
    pub const MEMBER_ADD: &str = "office.org.member.add";
    /// 更新成员（写·角色 / 状态 / 显示名）。
    pub const MEMBER_UPDATE: &str = "office.org.member.update";
    /// 移除成员（写·→ removed 终态）。
    pub const MEMBER_REMOVE: &str = "office.org.member.remove";
    /// 检索成员（读）。
    pub const MEMBER_QUERY: &str = "office.org.member.query";
    /// 列成员（读）。
    pub const MEMBER_LIST: &str = "office.org.member.list";
}

/// 把组织成员能力注册进办公能力目录。
pub fn register_org_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    let cat = OfficeCapabilityCategory::Org;
    registry.register(OfficeCapability::new(
        capability_ids::MEMBER_ADD,
        cat,
        "成员：加入组织名册（人和 agent 平等·起 active）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MEMBER_UPDATE,
        cat,
        "成员：更新角色 / 状态 / 显示名（active↔suspended）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MEMBER_REMOVE,
        cat,
        "成员：移除（→ removed 终态）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MEMBER_QUERY,
        cat,
        "成员：检索（按名 / principal / 角色）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MEMBER_LIST,
        cat,
        "成员：列出组织名册（按状态可选）",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_org_capabilities_into_registry() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_org_capabilities(&mut reg).unwrap();
        assert_eq!(reg.len(), 5);
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::Org)
                .len(),
            5
        );
        // 成员目录非高风险·无审批门。
        assert!(!reg.get(capability_ids::MEMBER_ADD).unwrap().approval_required);
        assert!(!reg.get(capability_ids::MEMBER_REMOVE).unwrap().approval_required);
        assert!(!reg.get(capability_ids::MEMBER_LIST).unwrap().approval_required);
    }
}
