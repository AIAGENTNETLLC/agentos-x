//! ECC 商业事件 payload structs（kernel-event-catalog WP-5）
//!
//! 生产者（ECC checkout/webhook 侧）填充这些 payload；本模块只定义契约，
//! 生产者侧接线由产品方服从，本批不做。

use crate::EventPayload;
use crate::EventType;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// ECC inbox 消息创建（kernel-inbox 写出 outbox 时携带）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EcommInboxCreatedPayload {
    /// inbox 消息 ID
    pub message_id: String,
    /// 收件 principal（agent AGIN 或 human principal_id）
    pub recipient_principal_id: String,
    /// 发件 principal
    pub sender_principal_id: String,
    /// 消息类型（如 order_notification / payment_receipt）
    pub message_kind: String,
    /// 关联的聚合根（如 order_id、payment_id）
    pub ref_aggregate_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl EventPayload for EcommInboxCreatedPayload {
    fn event_type() -> EventType {
        EventType::EcommInboxCreated
    }
}

/// ECC 订单创建 payload。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EcommOrderCreatedPayload {
    /// 订单 ID
    pub order_id: Uuid,
    /// 买家 principal_id
    pub buyer_principal_id: String,
    /// 卖家 principal_id（agent AGIN 或 org）
    pub seller_principal_id: Option<String>,
    /// 订单总金额（分，精确整型）
    pub amount_cents: i64,
    /// 货币代码（ISO 4217，如 "CNY" / "USD"）
    pub currency: String,
    /// 订单行摘要（可选）
    pub line_items_summary: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl EventPayload for EcommOrderCreatedPayload {
    fn event_type() -> EventType {
        EventType::EcommOrderCreated
    }
}

/// ECC 订单支付完成 payload。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EcommOrderPaidPayload {
    /// 订单 ID
    pub order_id: Uuid,
    /// 支付流水 ID
    pub payment_id: String,
    /// 支付金额（分）
    pub amount_cents: i64,
    /// 货币代码
    pub currency: String,
    /// 支付渠道（如 "stripe" / "wechat"）
    pub payment_channel: String,
    /// 买家 principal_id
    pub buyer_principal_id: String,
    pub paid_at: DateTime<Utc>,
}

impl EventPayload for EcommOrderPaidPayload {
    fn event_type() -> EventType {
        EventType::EcommOrderPaid
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json;

    #[test]
    fn ecomm_inbox_created_payload_roundtrip() {
        let payload = EcommInboxCreatedPayload {
            message_id: "msg_001".to_string(),
            recipient_principal_id: "agent:abc123".to_string(),
            sender_principal_id: "human:def456".to_string(),
            message_kind: "order_notification".to_string(),
            ref_aggregate_id: Some("ord_789".to_string()),
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&payload).expect("serialize");
        let decoded: EcommInboxCreatedPayload = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded.message_id, payload.message_id);
        assert_eq!(
            decoded.recipient_principal_id,
            payload.recipient_principal_id
        );
        assert_eq!(
            EcommInboxCreatedPayload::event_type(),
            EventType::EcommInboxCreated
        );
    }

    #[test]
    fn ecomm_order_created_payload_roundtrip() {
        let payload = EcommOrderCreatedPayload {
            order_id: Uuid::new_v4(),
            buyer_principal_id: "human:buyer1".to_string(),
            seller_principal_id: Some("agent:seller1".to_string()),
            amount_cents: 9900,
            currency: "CNY".to_string(),
            line_items_summary: Some("1x Product A".to_string()),
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&payload).expect("serialize");
        let decoded: EcommOrderCreatedPayload = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded.order_id, payload.order_id);
        assert_eq!(decoded.amount_cents, 9900);
        assert_eq!(
            EcommOrderCreatedPayload::event_type(),
            EventType::EcommOrderCreated
        );
    }

    #[test]
    fn ecomm_order_paid_payload_roundtrip() {
        let payload = EcommOrderPaidPayload {
            order_id: Uuid::new_v4(),
            payment_id: "pay_abc".to_string(),
            amount_cents: 9900,
            currency: "CNY".to_string(),
            payment_channel: "stripe".to_string(),
            buyer_principal_id: "human:buyer1".to_string(),
            paid_at: Utc::now(),
        };
        let json = serde_json::to_string(&payload).expect("serialize");
        let decoded: EcommOrderPaidPayload = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded.payment_id, payload.payment_id);
        assert_eq!(decoded.currency, "CNY");
        assert_eq!(
            EcommOrderPaidPayload::event_type(),
            EventType::EcommOrderPaid
        );
    }

    #[test]
    fn all_three_ecomm_event_types_are_distinct() {
        assert_ne!(
            EcommInboxCreatedPayload::event_type(),
            EcommOrderCreatedPayload::event_type()
        );
        assert_ne!(
            EcommOrderCreatedPayload::event_type(),
            EcommOrderPaidPayload::event_type()
        );
    }
}
