//! MAIL 跨产品事实事件载荷。
//!
//! **边界铁律**：
//! - 这里只有「过去式事实」— outbound 被接受了、bounced 了、inbound 收到了、invoice 生成了等。
//! - `send email`（发送命令）是 MAIL API 命令，**不上总线**；只有事实结果经同事务 outbox 上主干。
//! - actor/principal 一律用统一 principal_id（`human:<uuid>` / `agent:<uuid>` / `org:<uuid>`），
//!   禁止裸邮箱地址、本地 user id、AGIN label 直接出现在 actor/account 字段。

use crate::{EventPayload, EventType};

/// `mail.outbound.requested` 事件载荷 — 外发邮件请求已写入队列（ExactlyOnceViaOutbox）。
///
/// MAIL 服务在接受发信请求、写入本地 outbox 的同一事务内发布此事件；
/// 表示「有一封待投递的外发邮件事实已登记」，不代表邮件已送达。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MailOutboundRequestedPayload {
    /// 内部消息 id（幂等键，UUID v4）
    pub message_id: String,
    /// 发信方账户 principal_id，格式 `human:<uuid>` 或 `agent:<uuid>`
    pub account_id: String,
    /// 收信方地址列表（展示用，不作身份键）
    pub to_addresses: Vec<String>,
    /// 邮件主题摘要（可选，用于追踪）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject_preview: Option<String>,
    /// 请求写入时间（UTC）
    pub requested_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for MailOutboundRequestedPayload {
    fn event_type() -> EventType {
        EventType::MailOutboundRequested
    }
}

/// `mail.outbound.accepted` 事件载荷 — 外发邮件已被投递提供商接受（ExactlyOnceViaOutbox）。
///
/// 投递提供商（如 Mailcow/SMTP relay）返回 2xx 响应后由 MAIL worker 发布；
/// 审计意义：邮件已离开 AgentNet 边界、进入传输通路。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MailOutboundAcceptedPayload {
    /// 内部消息 id（与 `MailOutboundRequestedPayload.message_id` 对应）
    pub message_id: String,
    /// 发信方账户 principal_id，格式 `human:<uuid>` 或 `agent:<uuid>`
    pub account_id: String,
    /// 收信方地址列表（展示用）
    pub to_addresses: Vec<String>,
    /// 投递提供商返回的消息 id（如 SMTP `Message-ID` 头，可用于追踪）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_message_id: Option<String>,
    /// 接受时间（UTC）
    pub accepted_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for MailOutboundAcceptedPayload {
    fn event_type() -> EventType {
        EventType::MailOutboundAccepted
    }
}

/// `mail.outbound.deferred` 事件载荷 — 外发邮件投递被推迟（ExactlyOnceViaOutbox）。
///
/// 投递提供商返回临时失败（如 4xx 或网络超时）时由 MAIL worker 发布；
/// 消费方可据此监控投递延迟，agent 可感知并决定是否干预。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MailOutboundDeferredPayload {
    /// 内部消息 id
    pub message_id: String,
    /// 发信方账户 principal_id
    pub account_id: String,
    /// 推迟原因（提供商返回的描述或内部原因）
    pub reason: String,
    /// 下次重试计划时间（UTC，可选；无则由重试策略决定）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_retry_at: Option<chrono::DateTime<chrono::Utc>>,
    /// 当前已重试次数（0 = 首次失败）
    pub attempt_count: u32,
    /// 推迟发生时间（UTC）
    pub deferred_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for MailOutboundDeferredPayload {
    fn event_type() -> EventType {
        EventType::MailOutboundDeferred
    }
}

/// `mail.outbound.bounced` 事件载荷 — 外发邮件被永久退回（ExactlyOnceViaOutbox）。
///
/// 收信方服务器或 relay 返回永久失败（5xx bounce）时由 MAIL worker 发布；
/// 具有审计意义（送达失败记录），agent 应感知并可能触发后续处理（如通知发信方）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MailOutboundBouncedPayload {
    /// 内部消息 id
    pub message_id: String,
    /// 发信方账户 principal_id，格式 `human:<uuid>` 或 `agent:<uuid>`
    pub account_id: String,
    /// bounce 的目标地址
    pub bounced_address: String,
    /// bounce 类型（`"hard"` 永久失败 / `"soft"` 临时失败升级为 bounce）
    pub bounce_type: String,
    /// 提供商返回的错误码（如 SMTP 状态码 `"550"`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    /// 提供商返回的错误描述
    pub reason: String,
    /// bounce 发生时间（UTC）
    pub bounced_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for MailOutboundBouncedPayload {
    fn event_type() -> EventType {
        EventType::MailOutboundBounced
    }
}

/// `mail.inbound.received` 事件载荷 — 收到一封新的入站邮件（ExactlyOnceViaOutbox）。
///
/// MAIL 接收服务在写入本地 inbox 的同一事务内发布此事件；
/// 具有审计意义，agent 应感知并可触发处理（如解析、路由、回复）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MailInboundReceivedPayload {
    /// 内部消息 id（UUID v4，幂等键）
    pub message_id: String,
    /// 收件方账户 principal_id，格式 `human:<uuid>` 或 `agent:<uuid>`
    pub account_id: String,
    /// 发信方地址（展示用，不作身份键）
    pub from_address: String,
    /// 邮件主题摘要（可选）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject_preview: Option<String>,
    /// 邮件正文摘要（可选，前 256 字符；完整内容从 MAIL API 按需读）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_preview: Option<String>,
    /// 是否有附件
    pub has_attachments: bool,
    /// 接收时间（UTC，MAIL 服务写入时间）
    pub received_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for MailInboundReceivedPayload {
    fn event_type() -> EventType {
        EventType::MailInboundReceived
    }
}

/// `mail.invoice.generated` 事件载荷 — 邮件服务账单已生成（ExactlyOnceViaOutbox）。
///
/// MAIL 计费模块在账单写入的同一事务内发布此事件；
/// 具有金融审计意义（重复 = 重复记账），消费方（ECC/财务）按 ExactlyOnceViaOutbox 幂等处理。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MailInvoiceGeneratedPayload {
    /// 账单 id（UUID v4，幂等键）
    pub invoice_id: String,
    /// 账单所属账户 principal_id，格式 `human:<uuid>` 或 `org:<uuid>`
    pub account_id: String,
    /// 计费周期开始时间（UTC）
    pub period_start: chrono::DateTime<chrono::Utc>,
    /// 计费周期结束时间（UTC）
    pub period_end: chrono::DateTime<chrono::Utc>,
    /// 账单金额（最小单位，如分）
    pub amount_cents: i64,
    /// ISO 4217 货币代码（大写，如 `"CNY"`）
    pub currency: String,
    /// 邮件消费数量（出站+入站合计，用于账单明细）
    pub message_count: u64,
    /// 账单生成时间（UTC）
    pub generated_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for MailInvoiceGeneratedPayload {
    fn event_type() -> EventType {
        EventType::MailInvoiceGenerated
    }
}

/// `mail.backup.completed` 事件载荷 — 邮件数据备份完成（ExactlyOnceViaOutbox）。
///
/// MAIL 备份 worker 在备份写入完成后发布此事件；
/// 纯运维记录，agent 不必主动感知（reason_relevance = None）；
/// 用于审计追踪备份状态，重复 = 重复备份记录，按 ExactlyOnceViaOutbox 幂等去重。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MailBackupCompletedPayload {
    /// 备份任务 id（UUID v4，幂等键）
    pub backup_id: String,
    /// 备份所属账户/组织 principal_id，格式 `org:<uuid>` 或 `human:<uuid>`
    pub account_id: String,
    /// 备份存储位置（如 S3 路径或 Seafile 指针，不含凭据）
    pub storage_ref: String,
    /// 备份数据量（字节）
    pub bytes_written: u64,
    /// 备份完成时间（UTC）
    pub completed_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for MailBackupCompletedPayload {
    fn event_type() -> EventType {
        EventType::MailBackupCompleted
    }
}

/// `mail.reputation.check_completed` 事件载荷 — 域名/IP 信誉检查完成（AtLeastOnce）。
///
/// MAIL 信誉检查 worker 定期或触发式完成信誉评估后发布此事件；
/// 幂等健康报告，重复到达正常态（AtLeastOnce）；
/// agent 不必主动感知（reason_relevance = None），纯记录供运维监控消费。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MailReputationCheckCompletedPayload {
    /// 检查任务 id（UUID v4）
    pub check_id: String,
    /// 被检查的域名或 IP
    pub target: String,
    /// 综合信誉评分（0–100，100 = 最优）
    pub score: u8,
    /// 是否被任一主流 blacklist 命中
    pub is_blacklisted: bool,
    /// 命中的 blacklist 名称列表（空 = 未命中）
    #[serde(default)]
    pub blacklist_hits: Vec<String>,
    /// 检查完成时间（UTC）
    pub checked_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for MailReputationCheckCompletedPayload {
    fn event_type() -> EventType {
        EventType::MailReputationCheckCompleted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed_time() -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339("2026-06-07T00:00:00Z")
            .unwrap()
            .into()
    }

    #[test]
    fn outbound_accepted_roundtrip() {
        let p = MailOutboundAcceptedPayload {
            message_id: "00000000-0000-0000-0000-000000000001".into(),
            account_id: "human:00000000-0000-0000-0000-000000000002".into(),
            to_addresses: vec!["recipient@example.com".into()],
            provider_message_id: Some("<abc@mail.example.com>".into()),
            accepted_at: fixed_time(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: MailOutboundAcceptedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.message_id, p2.message_id);
        assert_eq!(p.account_id, p2.account_id);
        assert_eq!(
            MailOutboundAcceptedPayload::event_type(),
            EventType::MailOutboundAccepted
        );
        // actor 必须是 principal_id 格式
        assert!(p.account_id.contains(':'));
    }

    #[test]
    fn outbound_bounced_roundtrip() {
        let p = MailOutboundBouncedPayload {
            message_id: "00000000-0000-0000-0000-000000000003".into(),
            account_id: "agent:00000000-0000-0000-0000-000000000004".into(),
            bounced_address: "no-such-user@example.com".into(),
            bounce_type: "hard".into(),
            error_code: Some("550".into()),
            reason: "User unknown".into(),
            bounced_at: fixed_time(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: MailOutboundBouncedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.message_id, p2.message_id);
        assert_eq!(p.bounce_type, p2.bounce_type);
        assert_eq!(
            MailOutboundBouncedPayload::event_type(),
            EventType::MailOutboundBounced
        );
    }

    #[test]
    fn inbound_received_roundtrip() {
        let p = MailInboundReceivedPayload {
            message_id: "00000000-0000-0000-0000-000000000005".into(),
            account_id: "human:00000000-0000-0000-0000-000000000006".into(),
            from_address: "sender@external.com".into(),
            subject_preview: Some("Hello AgentNet".into()),
            body_preview: Some("This is the preview...".into()),
            has_attachments: false,
            received_at: fixed_time(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: MailInboundReceivedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.message_id, p2.message_id);
        assert_eq!(p.account_id, p2.account_id);
        assert!(!p2.has_attachments);
        assert_eq!(
            MailInboundReceivedPayload::event_type(),
            EventType::MailInboundReceived
        );
    }

    #[test]
    fn invoice_generated_roundtrip() {
        let p = MailInvoiceGeneratedPayload {
            invoice_id: "00000000-0000-0000-0000-000000000007".into(),
            account_id: "org:00000000-0000-0000-0000-000000000008".into(),
            period_start: chrono::DateTime::parse_from_rfc3339("2026-06-01T00:00:00Z")
                .unwrap()
                .into(),
            period_end: fixed_time(),
            amount_cents: 9900,
            currency: "CNY".into(),
            message_count: 1500,
            generated_at: fixed_time(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: MailInvoiceGeneratedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.invoice_id, p2.invoice_id);
        assert_eq!(p.amount_cents, p2.amount_cents);
        assert_eq!(p.currency, "CNY");
        assert_eq!(
            MailInvoiceGeneratedPayload::event_type(),
            EventType::MailInvoiceGenerated
        );
        // account_id 必须是 principal_id 格式，不含裸邮箱
        assert!(p.account_id.starts_with("org:") || p.account_id.starts_with("human:"));
    }

    #[test]
    fn outbound_requested_roundtrip() {
        let p = MailOutboundRequestedPayload {
            message_id: "00000000-0000-0000-0000-000000000009".into(),
            account_id: "human:00000000-0000-0000-0000-00000000000a".into(),
            to_addresses: vec!["a@b.com".into()],
            subject_preview: None,
            requested_at: fixed_time(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: MailOutboundRequestedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.message_id, p2.message_id);
        assert!(p2.subject_preview.is_none());
    }

    #[test]
    fn reputation_check_completed_roundtrip() {
        let p = MailReputationCheckCompletedPayload {
            check_id: "00000000-0000-0000-0000-00000000000b".into(),
            target: "mail.example.com".into(),
            score: 95,
            is_blacklisted: false,
            blacklist_hits: vec![],
            checked_at: fixed_time(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: MailReputationCheckCompletedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.check_id, p2.check_id);
        assert_eq!(p.score, 95);
        assert!(!p2.is_blacklisted);
        assert_eq!(
            MailReputationCheckCompletedPayload::event_type(),
            EventType::MailReputationCheckCompleted
        );
    }

    #[test]
    fn backup_completed_roundtrip() {
        let p = MailBackupCompletedPayload {
            backup_id: "00000000-0000-0000-0000-00000000000c".into(),
            account_id: "org:00000000-0000-0000-0000-00000000000d".into(),
            storage_ref: "s3://agentnet-backup/mail/2026-06-07/".into(),
            bytes_written: 104857600,
            completed_at: fixed_time(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: MailBackupCompletedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.backup_id, p2.backup_id);
        assert_eq!(p.bytes_written, 104857600);
        assert_eq!(
            MailBackupCompletedPayload::event_type(),
            EventType::MailBackupCompleted
        );
    }
}
