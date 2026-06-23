//! 客服能力注册（让 agent 开机即自知"我能受理工单/分派/响应客户/升级/关闭 + 管客户档案 + 记满意度 + 扫 SLA"）。
//!
//! 复用 office-suite-core 的 [`office_suite_core::OfficeCapabilityRegistry`]。
//! 读类（query/scan）不门；写类不标审批门，除非对客户发声——
//! `ticket.respond`（对客户发声·对外承诺）标 approval_required（需人工点头）。
//! 知识库复用 office-docs（不重造·不出能力）。

/// 客服能力 id。
pub mod capability_ids {
    /// 建工单（写）。
    pub const TICKET_CREATE: &str = "office.customerservice.ticket.create";
    /// 分派工单（写）。
    pub const TICKET_ASSIGN: &str = "office.customerservice.ticket.assign";
    /// 工单响应（写·对客户发声·需审批门）。
    pub const TICKET_RESPOND: &str = "office.customerservice.ticket.respond";
    /// 升级工单（写·拉高优先级）。
    pub const TICKET_ESCALATE: &str = "office.customerservice.ticket.escalate";
    /// 关闭工单（写）。
    pub const TICKET_CLOSE: &str = "office.customerservice.ticket.close";
    /// 查询工单（读）。
    pub const TICKET_QUERY: &str = "office.customerservice.ticket.query";
    /// 客户档案 upsert（写）。
    pub const CUSTOMER_UPSERT: &str = "office.customerservice.customer.upsert";
    /// 查询客户（读）。
    pub const CUSTOMER_QUERY: &str = "office.customerservice.customer.query";
    /// 记录满意度（写）。
    pub const CSAT_RECORD: &str = "office.customerservice.csat.record";
    /// SLA 扫描（读·列逾期工单）。
    pub const SLA_SCAN: &str = "office.customerservice.sla.scan";
}

/// 把客服能力注册进办公能力目录。
pub fn register_customerservice_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    let cat = OfficeCapabilityCategory::CustomerService;
    registry.register(OfficeCapability::new(
        capability_ids::TICKET_CREATE,
        cat,
        "工单：建工单（new·manual 全链·channel=im 自动建单待 M5）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::TICKET_ASSIGN,
        cat,
        "工单：分派给处理人（new→open 认领）",
    ))?;
    registry.register(
        OfficeCapability::new(
            capability_ids::TICKET_RESPOND,
            cat,
            "工单：响应客户（对外发声·落 outbound 消息·IM 投递待 M5·需人工点头）",
        )
        .with_approval_required(),
    )?;
    registry.register(OfficeCapability::new(
        capability_ids::TICKET_ESCALATE,
        cat,
        "工单：升级（拉高优先级 low→urgent）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::TICKET_CLOSE,
        cat,
        "工单：关闭（→ closed 终态）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::TICKET_QUERY,
        cat,
        "工单：查询 / 列出 / 看往来消息",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::CUSTOMER_UPSERT,
        cat,
        "客户：建 / 更新客户档案",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::CUSTOMER_QUERY,
        cat,
        "客户：检索 / 列出客户",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::CSAT_RECORD,
        cat,
        "满意度：记录 CSAT 评分（1-5）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::SLA_SCAN,
        cat,
        "SLA：扫描逾期工单（超 sla_due_at 未解决）",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_customerservice_capabilities_into_registry() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_customerservice_capabilities(&mut reg).unwrap();
        assert_eq!(reg.len(), 10);
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::CustomerService)
                .len(),
            10
        );
        // 对客户发声标审批门。
        assert!(reg.get(capability_ids::TICKET_RESPOND).unwrap().approval_required);
        // 读 / 普通写不强制审批门。
        assert!(!reg.get(capability_ids::TICKET_QUERY).unwrap().approval_required);
        assert!(!reg.get(capability_ids::TICKET_CREATE).unwrap().approval_required);
        assert!(!reg.get(capability_ids::SLA_SCAN).unwrap().approval_required);
        assert!(!reg.get(capability_ids::CUSTOMER_UPSERT).unwrap().approval_required);
    }
}
