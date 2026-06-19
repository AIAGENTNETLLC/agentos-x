//! 邮件能力注册（让 agent 开机即自知"我能发审批通知 / 会议邀请 / 系统通知 + 查邮箱"）。
//!
//! 复用 office-suite-core 的 [`office_suite_core::OfficeCapabilityRegistry`]。
//! 邮件能力是**薄客户端能力**：底层都映射到 MAIL Mail API，本 crate 只代理调用。
//! 发信本身不强制再套办公审批门（被通知的业务动作由各业务 crate 自己标 approval_required）。

/// 邮件能力 id。
pub mod capability_ids {
    /// 发系统/审批通知（消费 MAIL `system.transactional_notice` 等模板发出站事务邮件）。
    pub const SEND_NOTICE: &str = "office.mail.send_notice";
    /// 发会议邀请（会议邀请 / 日历通知·走 MAIL 通知模板）。
    pub const SEND_MEETING_INVITE: &str = "office.mail.send_meeting_invite";
    /// 查邮箱入站索引（消费 MAIL `GET /mail/v1/inbound/messages`·只读摘要）。
    pub const LIST_INBOX: &str = "office.mail.list_inbox";
    /// 查单封出站邮件状态（消费 MAIL `GET /mail/v1/messages/{id}`·反查投递结果）。
    pub const READ_MESSAGE_STATUS: &str = "office.mail.read_message_status";
}

/// 把邮件能力注册进办公能力目录。
pub fn register_mail_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    let cat = OfficeCapabilityCategory::Mail;
    registry.register(OfficeCapability::new(
        capability_ids::SEND_NOTICE,
        cat,
        "发送系统/审批通知邮件：选 MAIL 模板填变量经 MAIL Mail API 发出（薄客户端·不自建模板）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::SEND_MEETING_INVITE,
        cat,
        "发送会议邀请邮件：会议/日历通知走 MAIL 通知模板",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::LIST_INBOX,
        cat,
        "查询邮箱入站索引：经 MAIL 入站索引契约读摘要（不绕过 MAIL 直读 mailbox）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::READ_MESSAGE_STATUS,
        cat,
        "查询出站邮件状态：经 MAIL 反查投递结果（queued/accepted/deferred/bounced）",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_mail_capabilities_into_registry() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_mail_capabilities(&mut reg).unwrap();
        assert_eq!(reg.len(), 4);
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::Mail)
                .len(),
            4
        );
        // 发信能力本身不强制办公审批门。
        assert!(!reg.get(capability_ids::SEND_NOTICE).unwrap().approval_required);
        assert_eq!(
            office_suite_core::OfficeCapabilityCategory::Mail.as_str(),
            "mail"
        );
    }
}
