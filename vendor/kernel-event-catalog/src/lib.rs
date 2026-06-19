pub mod dead_letter;
pub mod envelope;
pub mod event_type;
pub mod idempotency;
pub mod payloads;
pub mod reason;

pub use dead_letter::{DeadLetterEntry, DeadLetterReason};
pub use envelope::{EventEnvelope, RetrySemantics};
pub use event_type::EventType;
pub use idempotency::{IdempotencyKey, IdempotencyParseError};
pub use payloads::*;
pub use reason::{ReasonRelevance, ReasonTriggerKind};

/// Marker trait for strongly-typed event payloads.
///
/// Implementors must be serializable and identify their [`EventType`].
pub trait EventPayload:
    serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static
{
    /// Returns the [`EventType`] discriminant for this payload.
    fn event_type() -> EventType;

    /// Returns the schema version for this payload (default: 1).
    fn schema_version() -> u32 {
        1
    }
}
