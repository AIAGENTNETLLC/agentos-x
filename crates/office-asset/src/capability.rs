//! 统一资产库能力注册（让 agent 开机即自知"我能登记/检索/更新/分配/退役公司资产"）。
//!
//! 复用 office-suite-core 的 [`office_suite_core::OfficeCapabilityRegistry`]。
//! 读类（query/list）不门；写类不标审批门（资产登记是内部文书·非对外承诺·非动钱）。

/// 资产能力 id。
pub mod capability_ids {
    /// 登记资产（写）。
    pub const ASSET_REGISTER: &str = "office.asset.register";
    /// 更新资产（写）。
    pub const ASSET_UPDATE: &str = "office.asset.update";
    /// 检索资产（读）。
    pub const ASSET_QUERY: &str = "office.asset.query";
    /// 列出资产（读）。
    pub const ASSET_LIST: &str = "office.asset.list";
    /// 退役资产（写）。
    pub const ASSET_RETIRE: &str = "office.asset.retire";
    /// 分配资产给 principal（写）。
    pub const ASSET_ASSIGN: &str = "office.asset.assign";
}

/// 把资产库能力注册进办公能力目录。
pub fn register_asset_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    let cat = OfficeCapabilityCategory::Asset;
    registry.register(OfficeCapability::new(
        capability_ids::ASSET_REGISTER,
        cat,
        "资产：登记资产（文件 / 设备 / 许可证 / 凭证引用·active）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::ASSET_UPDATE,
        cat,
        "资产：更新资产（名称 / ref_uri / 标签 / 元数据）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::ASSET_QUERY,
        cat,
        "资产：检索资产（按关键词 name / tag）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::ASSET_LIST,
        cat,
        "资产：列出资产（按类型 / 状态过滤）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::ASSET_RETIRE,
        cat,
        "资产：退役资产（active→retired 终态）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::ASSET_ASSIGN,
        cat,
        "资产：分配资产给 principal（设负责人）",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_asset_capabilities_into_registry() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_asset_capabilities(&mut reg).unwrap();
        assert_eq!(reg.len(), 6);
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::Asset)
                .len(),
            6
        );
        // 资产能力均不强制审批门（内部文书）。
        assert!(!reg.get(capability_ids::ASSET_REGISTER).unwrap().approval_required);
        assert!(!reg.get(capability_ids::ASSET_RETIRE).unwrap().approval_required);
        assert!(!reg.get(capability_ids::ASSET_QUERY).unwrap().approval_required);
    }
}
