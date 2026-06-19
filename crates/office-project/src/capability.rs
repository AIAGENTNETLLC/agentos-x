//! 项目 / OKR / 绩效能力注册（让 agent 开机即自知"我能建项目 / 管工作项 / 定 OKR / 评绩效"）。
//!
//! 复用 office-suite-core 的 [`office_suite_core::OfficeCapabilityRegistry`]·分类
//! [`office_suite_core::OfficeCapabilityCategory::Project`]。
//! 绩效评分提交（[`capability_ids::SUBMIT_REVIEW`]）标 `approval_required`（高敏·涉薪酬建议·
//! 后续批次接审批门），其余日常动作不强制审批。

/// 项目 / OKR / 绩效能力 id。
pub mod capability_ids {
    // ---- 项目 ----
    /// 创建 / 编辑项目。
    pub const MANAGE_PROJECT: &str = "office.project.manage_project";
    /// 项目状态流转（启动 / 挂起 / 完成 / 取消）。
    pub const TRANSITION_PROJECT: &str = "office.project.transition_project";
    /// 创建 / 编辑工作项（任务 / 故事 / 史诗 / 缺陷）。
    pub const MANAGE_WORK_ITEM: &str = "office.project.manage_work_item";
    /// 工作项状态流转（看板推进 / 回退 / 取消）。
    pub const TRANSITION_WORK_ITEM: &str = "office.project.transition_work_item";
    /// 创建 / 编辑里程碑。
    pub const MANAGE_MILESTONE: &str = "office.project.manage_milestone";

    // ---- OKR ----
    /// 创建 / 编辑 OKR 目标与关键结果。
    pub const MANAGE_OBJECTIVE: &str = "office.project.manage_objective";
    /// 更新关键结果进度（current_value 推进）。
    pub const UPDATE_KEY_RESULT: &str = "office.project.update_key_result";

    // ---- 绩效 ----
    /// 创建 / 编辑 KPI。
    pub const MANAGE_KPI: &str = "office.project.manage_kpi";
    /// 发起 / 编辑绩效评审。
    pub const MANAGE_REVIEW: &str = "office.project.manage_review";
    /// 提交绩效评分（高敏·涉薪酬建议·需审批门）。
    pub const SUBMIT_REVIEW: &str = "office.project.submit_review";
    /// 安排 / 记录 1on1 谈话。
    pub const MANAGE_ONE_ON_ONE: &str = "office.project.manage_one_on_one";
}

/// 把项目 / OKR / 绩效能力注册进办公能力目录。
pub fn register_project_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    let cat = OfficeCapabilityCategory::Project;
    registry.register(OfficeCapability::new(
        capability_ids::MANAGE_PROJECT,
        cat,
        "项目管理：创建 / 编辑项目（负责人 / 起止日 / 描述）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::TRANSITION_PROJECT,
        cat,
        "项目状态流转：规划 / 启动 / 挂起 / 完成 / 取消（状态机校验）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MANAGE_WORK_ITEM,
        cat,
        "工作项管理：创建 / 编辑任务 / 故事 / 史诗 / 缺陷（父子层级 / 负责人 / 优先级）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::TRANSITION_WORK_ITEM,
        cat,
        "工作项状态流转：看板前进 / 回退一格 / 取消 / 重开（状态机校验）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MANAGE_MILESTONE,
        cat,
        "里程碑管理：创建 / 编辑里程碑（目标日期 / 关联工作项 / 达成状态）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MANAGE_OBJECTIVE,
        cat,
        "OKR 管理：创建 / 编辑目标与关键结果（周期 / 父子对齐 / 关联项目）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::UPDATE_KEY_RESULT,
        cat,
        "更新关键结果进度：推进 KR 当前值并自下而上聚合目标进度",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MANAGE_KPI,
        cat,
        "KPI 管理：创建 / 编辑绩效指标（目标值 / 权重 / 溯源 OKR）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MANAGE_REVIEW,
        cat,
        "绩效评审管理：发起 / 编辑评审（纳入 KPI / OKR / 优劣势）",
    ))?;
    registry.register(
        OfficeCapability::new(
            capability_ids::SUBMIT_REVIEW,
            cat,
            "提交绩效评分：综合评分并提交（高敏·涉薪酬建议·需审批门）",
        )
        .with_approval_required(),
    )?;
    registry.register(OfficeCapability::new(
        capability_ids::MANAGE_ONE_ON_ONE,
        cat,
        "1on1 管理：安排 / 记录一对一谈话（议程 / 纪要 / 行动项）",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_project_capabilities_into_registry() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_project_capabilities(&mut reg).unwrap();
        assert_eq!(reg.len(), 11);
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::Project)
                .len(),
            11
        );
        // 绩效评分提交高敏·需审批门
        assert!(
            reg.get(capability_ids::SUBMIT_REVIEW)
                .unwrap()
                .approval_required
        );
        // 日常动作不强制审批
        assert!(
            !reg.get(capability_ids::MANAGE_WORK_ITEM)
                .unwrap()
                .approval_required
        );
        assert!(
            !reg.get(capability_ids::UPDATE_KEY_RESULT)
                .unwrap()
                .approval_required
        );
    }
}
