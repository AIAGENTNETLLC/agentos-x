use crate::event_type::EventType;
use crate::idempotency::IdempotencyKey;

/// A record capturing an event that has exhausted retry attempts or cannot be processed.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeadLetterEntry {
    /// Unique identifier of the original event.
    pub event_id: String,
    /// Discriminant of the original event type.
    pub event_type: EventType,
    /// The full original `EventEnvelope` JSON, preserved for replay or forensics.
    pub original_envelope: serde_json::Value,
    /// Wall-clock time at which this dead-letter record was created.
    pub failed_at: chrono::DateTime<chrono::Utc>,
    /// Reason the event was dead-lettered.
    pub failure_reason: DeadLetterReason,
    /// Total number of delivery attempts made before dead-lettering.
    pub attempts: u32,
    /// Human-readable description of the last error encountered.
    pub last_error: String,
    /// Idempotency key from the original envelope, if present.
    pub idempotency_key: Option<IdempotencyKey>,
}

/// Categorises why an event was moved to the dead-letter store.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub enum DeadLetterReason {
    /// The event exceeded the maximum permitted retry count.
    MaxRetriesExceeded,
    /// The event payload does not match the expected schema version.
    SchemaMismatch,
    /// The event payload could not be deserialized.
    DeserializeError,
    /// A downstream consumer explicitly rejected the event.
    ConsumerRejected,
    /// The event payload triggered a safety/poison check.
    PoisonPayload,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::idempotency::IdempotencyKey;

    fn sample_entry() -> DeadLetterEntry {
        DeadLetterEntry {
            event_id: "evt-001".to_string(),
            event_type: EventType::PaymentReceived,
            original_envelope: serde_json::json!({"event_id": "evt-001"}),
            failed_at: chrono::DateTime::from_timestamp(0, 0).unwrap(),
            failure_reason: DeadLetterReason::MaxRetriesExceeded,
            attempts: 5,
            last_error: "connection refused".to_string(),
            idempotency_key: Some(IdempotencyKey {
                organization_id: "org-1".to_string(),
                resource_id: "pay-1".to_string(),
                action: "receive".to_string(),
                nonce: "n1".to_string(),
            }),
        }
    }

    #[test]
    fn dead_letter_entry_serde_roundtrip() {
        let entry = sample_entry();
        let json = serde_json::to_string(&entry).expect("serialize");
        let back: DeadLetterEntry = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.event_id, entry.event_id);
        assert_eq!(back.event_type, entry.event_type);
        assert_eq!(back.attempts, entry.attempts);
        assert_eq!(back.failure_reason, entry.failure_reason);
        assert_eq!(back.idempotency_key, entry.idempotency_key);
    }

    #[test]
    fn dead_letter_reason_all_variants_serde() {
        let variants = [
            DeadLetterReason::MaxRetriesExceeded,
            DeadLetterReason::SchemaMismatch,
            DeadLetterReason::DeserializeError,
            DeadLetterReason::ConsumerRejected,
            DeadLetterReason::PoisonPayload,
        ];
        for variant in &variants {
            let json = serde_json::to_string(variant).expect("serialize");
            let back: DeadLetterReason = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(*variant, back);
        }
    }

    #[test]
    fn dead_letter_entry_without_idempotency_key() {
        let mut entry = sample_entry();
        entry.idempotency_key = None;
        let json = serde_json::to_string(&entry).expect("serialize");
        let back: DeadLetterEntry = serde_json::from_str(&json).expect("deserialize");
        assert!(back.idempotency_key.is_none());
    }
}
