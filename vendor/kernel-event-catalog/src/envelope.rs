use crate::event_type::EventType;
use crate::idempotency::IdempotencyKey;
use crate::EventPayload;
use kernel_contracts::PrincipalRef;

/// Retry delivery semantics for an event. B2 will annotate per-EventType defaults.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RetrySemantics {
    /// Delivery is attempted one or more times; duplicates must be handled by consumers.
    AtLeastOnce,
    /// Delivery is attempted at most once; lost events are not retried.
    AtMostOnce,
    /// Exactly-once delivery via transactional outbox pattern.
    ExactlyOnceViaOutbox,
}

impl Default for RetrySemantics {
    fn default() -> Self {
        RetrySemantics::AtLeastOnce
    }
}

/// A typed envelope wrapping any event payload with routing and audit metadata.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(bound(deserialize = "P: serde::de::DeserializeOwned"))]
pub struct EventEnvelope<P: EventPayload> {
    /// UUID v4 unique identifier for this event instance.
    pub event_id: String,
    /// Canonical event type discriminant.
    pub event_type: EventType,
    /// Principal that caused this event.
    pub actor: PrincipalRef,
    /// Organization / tenant scope, if applicable.
    pub tenant: Option<String>,
    /// Caller-supplied idempotency key for deduplication at the producer side.
    /// Serialized as a plain colon-separated string on the wire.
    pub idempotency_key: Option<IdempotencyKey>,
    /// Wall-clock time when the event logically occurred.
    pub occurred_at: chrono::DateTime<chrono::Utc>,
    /// Schema version of the payload (matches `P::schema_version()`).
    pub payload_schema_version: u32,
    /// Strongly-typed event payload.
    pub payload: P,
    /// Optional reference to a persisted audit evidence record.
    pub audit_evidence_ref: Option<String>,
    /// Delivery retry semantics for this event.
    pub retry_semantics: RetrySemantics,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::payloads::payment::PaymentReceivedPayload;

    /// R1 锁契约：金融事件经 new() 构造，retry_semantics 必须从目录推导为
    /// ExactlyOnceViaOutbox，绝不被硬编码降级成 AtLeastOnce（重复计费风险）。
    #[test]
    fn new_derives_exactly_once_for_financial_event() {
        let payload = PaymentReceivedPayload {
            payment_id: "pay-1".into(),
            account_id: "acc-1".into(),
            amount_cents: 9900,
            currency: "USD".into(),
            received_at: chrono::Utc::now(),
            source_system: "stripe".into(),
            plan_id: None,
            seat_count: None,
            agentx_quota: None,
            org_id: None,
            subscription_period_end: None,
            purpose: None,
        };
        let env = EventEnvelope::new(PrincipalRef::default(), None, payload);
        assert_eq!(env.event_type, EventType::PaymentReceived);
        assert_eq!(env.retry_semantics, RetrySemantics::ExactlyOnceViaOutbox);
    }
}

impl<P: EventPayload> EventEnvelope<P> {
    /// Constructs a new envelope with a freshly generated `event_id` and `occurred_at = now`.
    ///
    /// `retry_semantics` 从 EventType 目录推导（非硬编码），保证金融/契约类事件
    /// （PaymentReceived/EntitlementActivated 等）得到 ExactlyOnceViaOutbox，
    /// 不被降级成 AtLeastOnce（重复计费/激活）。R1·2026-06-04 事件主线 REWORK。
    pub fn new(actor: PrincipalRef, tenant: Option<String>, payload: P) -> Self {
        let event_type = P::event_type();
        Self {
            event_id: uuid::Uuid::new_v4().to_string(),
            event_type,
            actor,
            tenant,
            idempotency_key: None,
            occurred_at: chrono::Utc::now(),
            payload_schema_version: P::schema_version(),
            payload,
            audit_evidence_ref: None,
            retry_semantics: event_type.retry_semantics(),
        }
    }
}
