//! 招聘能力注册（让 agent 开机即自知"我能发职位/管候选人/排面试/发offer/转入职"）。
//!
//! 复用 office-suite-core 的 [`office_suite_core::OfficeCapabilityRegistry`]。
//! 读类（query）不门；写类不标审批门，除非对外承诺 / 转入职——
//! `offer.issue`（对外承诺）/ `candidate.hire_handoff`（转入职建档）标 approval_required（需人工点头）。

/// 招聘能力 id。
pub mod capability_ids {
    /// 发布职位（写）。
    pub const JOB_PUBLISH: &str = "office.recruiting.job.publish";
    /// 管理职位状态（写）。
    pub const JOB_MANAGE: &str = "office.recruiting.job.manage";
    /// 查询职位（读）。
    pub const JOB_QUERY: &str = "office.recruiting.job.query";
    /// 候选人投递（写）。
    pub const CANDIDATE_APPLY: &str = "office.recruiting.candidate.apply";
    /// 候选人筛选推进 / 淘汰（写）。
    pub const CANDIDATE_SCREEN: &str = "office.recruiting.candidate.screen";
    /// 查询候选人（读）。
    pub const CANDIDATE_QUERY: &str = "office.recruiting.candidate.query";
    /// 安排面试（写）。
    pub const INTERVIEW_SCHEDULE: &str = "office.recruiting.interview.schedule";
    /// 评估面试（写）。
    pub const INTERVIEW_EVALUATE: &str = "office.recruiting.interview.evaluate";
    /// 发放 offer（写·对外承诺·需审批门）。
    pub const OFFER_ISSUE: &str = "office.recruiting.offer.issue";
    /// 裁决 offer（写）。
    pub const OFFER_DECIDE: &str = "office.recruiting.offer.decide";
    /// 录用转入职交接（写·转入职·需审批门）。
    pub const CANDIDATE_HIRE_HANDOFF: &str = "office.recruiting.candidate.hire_handoff";
}

/// 把招聘能力注册进办公能力目录。
pub fn register_recruiting_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    let cat = OfficeCapabilityCategory::Recruiting;
    registry.register(OfficeCapability::new(
        capability_ids::JOB_PUBLISH,
        cat,
        "职位：发布职位（建并置在招）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::JOB_MANAGE,
        cat,
        "职位：管理职位状态（draft→open→on_hold→closed）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::JOB_QUERY,
        cat,
        "职位：查询 / 列出职位",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::CANDIDATE_APPLY,
        cat,
        "候选人：投递简历建档",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::CANDIDATE_SCREEN,
        cat,
        "候选人：筛选推进 / 淘汰（阶段状态机）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::CANDIDATE_QUERY,
        cat,
        "候选人：查询 / 按职位列出",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::INTERVIEW_SCHEDULE,
        cat,
        "面试：安排面试轮次",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::INTERVIEW_EVALUATE,
        cat,
        "面试：评估面试（pending→pass/fail·写评分反馈）",
    ))?;
    registry.register(
        OfficeCapability::new(
            capability_ids::OFFER_ISSUE,
            cat,
            "offer：发放 offer（对外承诺·需人工点头）",
        )
        .with_approval_required(),
    )?;
    registry.register(OfficeCapability::new(
        capability_ids::OFFER_DECIDE,
        cat,
        "offer：裁决 offer（issued→accepted/declined/withdrawn）",
    ))?;
    registry.register(
        OfficeCapability::new(
            capability_ids::CANDIDATE_HIRE_HANDOFF,
            cat,
            "录用转入职：校 offer=accepted 后返 hr 建档载荷（转调 office.hr·需人工点头）",
        )
        .with_approval_required(),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_recruiting_capabilities_into_registry() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_recruiting_capabilities(&mut reg).unwrap();
        assert_eq!(reg.len(), 11);
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::Recruiting)
                .len(),
            11
        );
        // 对外承诺 / 转入职标审批门。
        assert!(reg.get(capability_ids::OFFER_ISSUE).unwrap().approval_required);
        assert!(reg
            .get(capability_ids::CANDIDATE_HIRE_HANDOFF)
            .unwrap()
            .approval_required);
        // 读 / 普通写不强制审批门。
        assert!(!reg.get(capability_ids::JOB_QUERY).unwrap().approval_required);
        assert!(!reg.get(capability_ids::OFFER_DECIDE).unwrap().approval_required);
        assert!(!reg.get(capability_ids::INTERVIEW_SCHEDULE).unwrap().approval_required);
    }
}
