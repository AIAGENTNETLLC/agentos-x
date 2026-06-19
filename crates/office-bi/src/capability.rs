//! BI 能力注册（让 agent 开机即自知"我能定数据集/指标/仪表板/发公告"）。
//!
//! 复用 office-suite-core 的 [`office_suite_core::OfficeCapabilityRegistry`]。
//! BI 动作多为只读 / 内部配置（定数据集、定指标、看仪表板），不强制审批门。

/// BI 能力 id。
pub mod capability_ids {
    /// 定义数据集（只读 SQL 模板）。
    pub const DATASET_MANAGE: &str = "office.bi.dataset.manage";
    /// 定义指标（聚合定义）。
    pub const METRIC_MANAGE: &str = "office.bi.metric.manage";
    /// 定义 / 查看仪表板（卡片布局）。
    pub const DASHBOARD_MANAGE: &str = "office.bi.dashboard.manage";
    /// 发布 / 撤下公告。
    pub const ANNOUNCEMENT_PUBLISH: &str = "office.bi.announcement.publish";
}

/// 把 BI 能力注册进办公能力目录。
pub fn register_bi_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    let cat = OfficeCapabilityCategory::Bi;
    registry.register(OfficeCapability::new(
        capability_ids::DATASET_MANAGE,
        cat,
        "数据集：定义只读 SQL 模板（查内置 PG 各 office schema 视图）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::METRIC_MANAGE,
        cat,
        "指标：定义聚合（count/sum/avg/min/max·指向数据集列）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::DASHBOARD_MANAGE,
        cat,
        "仪表板：卡片布局、引用指标、解析渲染",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::ANNOUNCEMENT_PUBLISH,
        cat,
        "公告：发布 / 撤下组织公告",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_bi_capabilities_into_registry() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_bi_capabilities(&mut reg).unwrap();
        assert_eq!(reg.len(), 4);
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::Bi)
                .len(),
            4
        );
        // BI 动作不强制审批门（只读 / 内部配置）。
        assert!(!reg.get(capability_ids::DATASET_MANAGE).unwrap().approval_required);
        assert!(!reg.get(capability_ids::ANNOUNCEMENT_PUBLISH).unwrap().approval_required);
    }
}
