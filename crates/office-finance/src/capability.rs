//! 财务能力注册（让 agent 开机即自知“我能记账 / 对账 / 出报表”）。
//!
//! 复用 office-suite-core 的 [`office_suite_core::OfficeCapabilityRegistry`]。
//! 财务能力默认不强制审批门（记账 / 对账 / 出报表是内部操作）；
//! 真正高风险动作（如对外推送过账到云财务）由调用方在 transport 层把关。

/// 财务能力 id。
pub mod capability_ids {
    /// 记账（登记复式凭证·借贷平衡校验）。
    pub const LEDGER_RECORD: &str = "office.finance.ledger.record";
    /// 对账（账面 vs 银行流水 / 对账单）。
    pub const RECONCILE: &str = "office.finance.reconcile";
    /// 出报表（资产负债表 / 利润表）。
    pub const REPORT: &str = "office.finance.report";
}

/// 把财务能力注册进办公能力目录。
pub fn register_finance_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    registry.register(OfficeCapability::new(
        capability_ids::LEDGER_RECORD,
        OfficeCapabilityCategory::Finance,
        "记账：登记复式凭证（借贷平衡校验·不平衡不予过账）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::RECONCILE,
        OfficeCapabilityCategory::Finance,
        "对账：账面与银行流水/对账单核对差额",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::REPORT,
        OfficeCapabilityCategory::Finance,
        "出报表：资产负债表 / 利润表",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_finance_capabilities_into_registry() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_finance_capabilities(&mut reg).unwrap();
        assert_eq!(reg.len(), 3);
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::Finance)
                .len(),
            3
        );
        // 财务能力默认不强制审批门
        assert!(!reg.get(capability_ids::LEDGER_RECORD).unwrap().approval_required);
    }
}
