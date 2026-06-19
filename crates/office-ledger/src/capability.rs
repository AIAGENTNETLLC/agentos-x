//! office-ledger 办公能力注册（agent 自知合同能力）。
//!
//! office-ledger 承载合同（contract）+ 数电票（fapiao）表结构。其中 **fapiao 能力由
//! office-fapiao 模块统一注册**（业务链路归 office-fapiao），本模块只注册**合同（Contract）**
//! 能力，避免 id 重复。范式对齐其余 office-* 模块。

/// 本模块稳定能力 id（snake_case·写审计 / 注册 key 用·改名会断链）。
pub mod capability_ids {
    /// 登记合同（含方向 / 关联引用）。
    pub const CREATE_CONTRACT: &str = "office.contract.create";
    /// 推进合同状态机（生效 / 履约 / 终止）。
    pub const UPDATE_CONTRACT_STATUS: &str = "office.contract.status.update";
    /// 关联合同到票据 / 项目 / 审批等引用对象。
    pub const LINK_CONTRACT: &str = "office.contract.link";
    /// 查询合同（只读）。
    pub const QUERY_CONTRACT: &str = "office.contract.query";
}

/// 向注册表登记合同能力（agent 自知用）。
pub fn register_contract_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    let cat = OfficeCapabilityCategory::Contract;
    registry.register(OfficeCapability::new(
        capability_ids::CREATE_CONTRACT,
        cat,
        "登记合同：创建合同记录（采购 / 销售方向 + 关联引用）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::UPDATE_CONTRACT_STATUS,
        cat,
        "合同状态：推进合同状态机（生效 / 履约 / 终止）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::LINK_CONTRACT,
        cat,
        "合同关联：把合同关联到票据 / 项目 / 审批等对象",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::QUERY_CONTRACT,
        cat,
        "查合同：按条件查询合同记录",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_contract_capabilities() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_contract_capabilities(&mut reg).unwrap();
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::Contract)
                .len(),
            4
        );
        assert!(reg.get(capability_ids::CREATE_CONTRACT).is_some());
    }
}
