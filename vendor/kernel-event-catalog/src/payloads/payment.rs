use crate::{EventPayload, EventType};

/// `payment.received` 事件载荷 — 支付渠道（Stripe 等）确认收款后发布到脊柱。
///
/// 树根 reconcile 消费者读取此结构写入 `identity_product_entitlements`。
/// 向后兼容：`plan_id` / `seat_count` / `agentx_quota` / `org_no` 均为 `Option`，
/// 旧消费者/旧消息反序列化时缺省为 `None`，reconcile 侧按 plan catalog 补默认值。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PaymentReceivedPayload {
    /// 渠道侧 payment id（如 Stripe payment_intent_id 或内部 payment_id）
    pub payment_id: String,
    /// AgentNet 账户 id
    pub account_id: String,
    /// 金额（最小单位，如分）
    pub amount_cents: i64,
    /// ISO 4217 货币代码，大写
    pub currency: String,
    /// 收款确认时间（渠道侧）
    pub received_at: chrono::DateTime<chrono::Utc>,
    /// 来源系统，如 "stripe" / "manual"
    pub source_system: String,

    // ── 树根 reconcile 扩展字段（所有 Option，向后兼容）──────────────────
    /// 购买的套餐 id（如 "team_monthly" / "enterprise_annual"）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
    /// 套餐含席位数（0 = 不含席位，按 plan catalog 默认）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seat_count: Option<i32>,
    /// 套餐含 AgentX 许可额度（0 = 不含）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agentx_quota: Option<i32>,
    /// 关联组织 id（个人账户可为 None）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub org_no: Option<String>,
    /// 订阅周期结束时间（订阅型套餐专用；一次性套餐可为 None）。
    /// 树根 reconcile 消费时写入 entitlement.expires_at，实现自动到期逻辑。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_period_end: Option<chrono::DateTime<chrono::Utc>>,
    /// 付款用途(share 消费计费桥)：`"topup"`=充值入 consumption_wallet 消费余额(按 amount_cents)，
    /// 缺省/`"subscription"`=订阅购买写权益(现有路径)。设计 SHARE_CONSUMPTION_BILLING_BRIDGE.md。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
}

impl EventPayload for PaymentReceivedPayload {
    fn event_type() -> EventType {
        EventType::PaymentReceived
    }
}

/// `subscription.renewed` 事件载荷 — 订阅续期成功（Stripe invoice.paid/subscription.updated）。
///
/// 树根 reconcile 消费者收到此事件后延长 `identity_product_entitlements.expires_at`。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SubscriptionRenewedPayload {
    /// 渠道侧 subscription id（如 Stripe subscription_id）
    pub subscription_id: String,
    /// AgentNet 账户 id
    pub account_id: String,
    /// 套餐 id（如 "team_monthly"）
    pub plan_id: String,
    /// 续期后订阅周期结束时间（新的到期时间）
    pub period_end: chrono::DateTime<chrono::Utc>,
    /// 续期确认时间（渠道侧）
    pub renewed_at: chrono::DateTime<chrono::Utc>,
    /// 来源系统，如 "stripe"
    pub source_system: String,
    /// 关联组织 id（个人账户可为 None）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub org_no: Option<String>,
}

impl EventPayload for SubscriptionRenewedPayload {
    fn event_type() -> EventType {
        EventType::SubscriptionRenewed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payment_received_roundtrip() {
        let p = PaymentReceivedPayload {
            payment_id: "pay-1".into(),
            account_id: "acc-1".into(),
            amount_cents: 9900,
            currency: "USD".into(),
            received_at: chrono::Utc::now(),
            source_system: "stripe".into(),
            plan_id: None,
            seat_count: None,
            agentx_quota: None,
            org_no: None,
            subscription_period_end: None,
            purpose: None,
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: PaymentReceivedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.amount_cents, p2.amount_cents);
        assert_eq!(
            PaymentReceivedPayload::event_type(),
            EventType::PaymentReceived
        );
    }

    #[test]
    fn payment_received_with_plan_roundtrip() {
        let p = PaymentReceivedPayload {
            payment_id: "pay-2".into(),
            account_id: "acc-2".into(),
            amount_cents: 29900,
            currency: "USD".into(),
            received_at: chrono::Utc::now(),
            source_system: "stripe".into(),
            plan_id: Some("team_monthly".into()),
            seat_count: Some(10),
            agentx_quota: Some(5),
            org_no: Some("org-abc".into()),
            subscription_period_end: None,
            purpose: None,
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: PaymentReceivedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p2.plan_id.as_deref(), Some("team_monthly"));
        assert_eq!(p2.seat_count, Some(10));
        assert_eq!(p2.agentx_quota, Some(5));
        assert_eq!(p2.org_no.as_deref(), Some("org-abc"));
    }

    #[test]
    fn old_payload_missing_optional_fields_deserializes_ok() {
        // 旧消息不含可选字段，反序列化必须成功（向后兼容）
        let old_json = r#"{
            "payment_id": "pay-old",
            "account_id": "acc-old",
            "amount_cents": 9900,
            "currency": "USD",
            "received_at": "2026-01-01T00:00:00Z",
            "source_system": "stripe"
        }"#;
        let p: PaymentReceivedPayload = serde_json::from_str(old_json).unwrap();
        assert_eq!(p.plan_id, None);
        assert_eq!(p.seat_count, None);
        assert_eq!(p.agentx_quota, None);
        assert_eq!(p.org_no, None);
        assert_eq!(p.subscription_period_end, None);
    }

    #[test]
    fn payment_received_with_subscription_period_end() {
        use chrono::TimeZone;
        let period_end = chrono::Utc.with_ymd_and_hms(2027, 6, 1, 0, 0, 0).unwrap();
        let p = PaymentReceivedPayload {
            payment_id: "pay-3".into(),
            account_id: "acc-3".into(),
            amount_cents: 9900,
            currency: "USD".into(),
            received_at: chrono::Utc::now(),
            source_system: "stripe".into(),
            plan_id: Some("team_monthly".into()),
            seat_count: None,
            agentx_quota: None,
            org_no: None,
            subscription_period_end: Some(period_end),
            purpose: None,
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: PaymentReceivedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p2.subscription_period_end, Some(period_end));
    }

    #[test]
    fn subscription_renewed_roundtrip() {
        use chrono::TimeZone;
        let period_end = chrono::Utc.with_ymd_and_hms(2027, 7, 1, 0, 0, 0).unwrap();
        let p = SubscriptionRenewedPayload {
            subscription_id: "sub-123".into(),
            account_id: "acc-1".into(),
            plan_id: "team_monthly".into(),
            period_end,
            renewed_at: chrono::Utc::now(),
            source_system: "stripe".into(),
            org_no: None,
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: SubscriptionRenewedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p2.subscription_id, "sub-123");
        assert_eq!(p2.plan_id, "team_monthly");
        assert_eq!(p2.period_end, period_end);
        assert_eq!(
            SubscriptionRenewedPayload::event_type(),
            EventType::SubscriptionRenewed
        );
    }

    #[test]
    fn subscription_renewed_with_org_roundtrip() {
        use chrono::TimeZone;
        let period_end = chrono::Utc.with_ymd_and_hms(2027, 8, 1, 0, 0, 0).unwrap();
        let p = SubscriptionRenewedPayload {
            subscription_id: "sub-456".into(),
            account_id: "acc-2".into(),
            plan_id: "enterprise_os_annual".into(),
            period_end,
            renewed_at: chrono::Utc::now(),
            source_system: "stripe".into(),
            org_no: Some("org-xyz".into()),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: SubscriptionRenewedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p2.org_no.as_deref(), Some("org-xyz"));
    }
}
