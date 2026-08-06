//! 财务能力注册（记账 / 对账 / 报表 / 税表 / 期间汇总）。

use office_suite_core::{OfficeCapability, OfficeCapabilityCategory, OfficeCapabilityRegistry};

/// 财务能力 id。
pub mod capability_ids {
    /// 记账（登记复式凭证·借贷平衡校验·落库）。
    pub const LEDGER_RECORD: &str = "office.finance.ledger.record";
    /// 对账（账面 vs 银行流水 / 对账单）。
    pub const RECONCILE: &str = "office.finance.reconcile";
    /// 出报表（资产负债表 / 利润表）。
    pub const REPORT: &str = "office.finance.report";
    /// 纳税申报表可打印导出（US/DE · 非税局 API）。
    pub const TAX_FORM_EXPORT: &str = "office.finance.tax_form.export";
    /// 期间汇总（税表/BI 数据源）。
    pub const PERIOD_SUMMARY: &str = "office.finance.period_summary";
    /// 作废凭证。
    pub const LEDGER_VOID: &str = "office.finance.ledger.void";
    /// 列凭证。
    pub const LEDGER_LIST: &str = "office.finance.ledger.list";
}

/// 把财务能力注册进办公能力目录。
pub fn register_finance_capabilities(
    registry: &mut OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    registry.register(OfficeCapability::new(
        capability_ids::LEDGER_RECORD,
        OfficeCapabilityCategory::Finance,
        "记账：登记复式凭证（借贷平衡校验·落库 finance schema）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::RECONCILE,
        OfficeCapabilityCategory::Finance,
        "对账：账面与银行流水/对账单核对差额",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::REPORT,
        OfficeCapabilityCategory::Finance,
        "出报表：资产负债表 / 利润表（可入参凭证或读库）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::TAX_FORM_EXPORT,
        OfficeCapabilityCategory::Finance,
        "纳税申报表输出：US Schedule C / DE EÜR 可打印草稿（非税局 API）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::PERIOD_SUMMARY,
        OfficeCapabilityCategory::Finance,
        "期间汇总：收入/费用/净利（税表与轻 BI 数据源）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::LEDGER_VOID,
        OfficeCapabilityCategory::Finance,
        "作废凭证（status=void·保留历史）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::LEDGER_LIST,
        OfficeCapabilityCategory::Finance,
        "列出已过账凭证",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_finance_capabilities_into_registry() {
        let mut reg = OfficeCapabilityRegistry::new();
        register_finance_capabilities(&mut reg).unwrap();
        assert!(reg.len() >= 7);
        assert!(reg.get(capability_ids::TAX_FORM_EXPORT).is_some());
        assert!(reg.get(capability_ids::LEDGER_RECORD).is_some());
    }
}
