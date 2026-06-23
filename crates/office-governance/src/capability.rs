//! 治理审计能力注册（让 agent 开机即自知"我能记/查审计 + 记/查合规 + 设/查治理策略"）。
//!
//! 复用 office-suite-core 的 [`office_suite_core::OfficeCapabilityRegistry`]。
//! 读类（query）不门；写类一般不门，除非定治理策略——
//! `policy.set`（改组织治理规则·高影响）标 approval_required（需人工点头）。

/// 治理能力 id。
pub mod capability_ids {
    /// 记审计事件（写·只追加）。
    pub const AUDIT_RECORD: &str = "office.governance.audit.record";
    /// 查审计事件（读）。
    pub const AUDIT_QUERY: &str = "office.governance.audit.query";
    /// 记合规检查（写·起 open）。
    pub const COMPLIANCE_RECORD: &str = "office.governance.compliance.record";
    /// 查合规记录（读·含状态流转 set_status）。
    pub const COMPLIANCE_QUERY: &str = "office.governance.compliance.query";
    /// 设治理策略（写·改组织规则·需审批门）。
    pub const POLICY_SET: &str = "office.governance.policy.set";
    /// 查治理策略（读）。
    pub const POLICY_QUERY: &str = "office.governance.policy.query";
}

/// 把治理能力注册进办公能力目录。
pub fn register_governance_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    let cat = OfficeCapabilityCategory::Governance;
    registry.register(OfficeCapability::new(
        capability_ids::AUDIT_RECORD,
        cat,
        "审计：记一条审计事件（actor/action/resource·只追加）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::AUDIT_QUERY,
        cat,
        "审计：查审计事件（按 actor / action / 时间）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::COMPLIANCE_RECORD,
        cat,
        "合规：建合规检查记录（open→reviewing→passed/failed）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::COMPLIANCE_QUERY,
        cat,
        "合规：查 / 列合规记录 / 推进状态",
    ))?;
    registry.register(
        OfficeCapability::new(
            capability_ids::POLICY_SET,
            cat,
            "策略：设治理策略（改组织规则·需人工点头）",
        )
        .with_approval_required(),
    )?;
    registry.register(OfficeCapability::new(
        capability_ids::POLICY_QUERY,
        cat,
        "策略：查 / 列治理策略",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_governance_capabilities_into_registry() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_governance_capabilities(&mut reg).unwrap();
        assert_eq!(reg.len(), 6);
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::Governance)
                .len(),
            6
        );
        // 定治理策略标审批门。
        assert!(reg.get(capability_ids::POLICY_SET).unwrap().approval_required);
        // 读 / 普通写不强制审批门。
        assert!(!reg.get(capability_ids::AUDIT_QUERY).unwrap().approval_required);
        assert!(!reg.get(capability_ids::AUDIT_RECORD).unwrap().approval_required);
        assert!(!reg.get(capability_ids::COMPLIANCE_RECORD).unwrap().approval_required);
        assert!(!reg.get(capability_ids::POLICY_QUERY).unwrap().approval_required);
    }
}
