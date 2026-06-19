/// A structured idempotency key for deduplicating events at the producer side.
///
/// Wire format (JSON) is a single string: `"{org}:{resource}:{action}:{nonce}"`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IdempotencyKey {
    pub organization_id: String,
    pub resource_id: String,
    pub action: String,
    pub nonce: String,
}

impl IdempotencyKey {
    /// Encodes the key as a colon-separated string.
    pub fn encode(&self) -> String {
        format!(
            "{}:{}:{}:{}",
            self.organization_id, self.resource_id, self.action, self.nonce
        )
    }

    /// Parses a colon-separated string into an `IdempotencyKey`.
    pub fn parse(s: &str) -> Result<Self, IdempotencyParseError> {
        let parts: Vec<&str> = s.splitn(4, ':').collect();
        if parts.len() != 4 {
            return Err(IdempotencyParseError::BadSegmentCount);
        }
        for part in &parts {
            if part.is_empty() {
                return Err(IdempotencyParseError::EmptySegment);
            }
        }
        Ok(IdempotencyKey {
            organization_id: parts[0].to_string(),
            resource_id: parts[1].to_string(),
            action: parts[2].to_string(),
            nonce: parts[3].to_string(),
        })
    }
}

/// Custom Serialize: encodes as a plain string on the wire.
impl serde::Serialize for IdempotencyKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.encode())
    }
}

/// Custom Deserialize: parses from a plain string on the wire.
impl<'de> serde::Deserialize<'de> for IdempotencyKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        IdempotencyKey::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// Errors returned by [`IdempotencyKey::parse`].
#[derive(Debug, thiserror::Error)]
pub enum IdempotencyParseError {
    #[error("idempotency key requires 4 segments separated by ':'")]
    BadSegmentCount,
    #[error("idempotency key segment must not be empty")]
    EmptySegment,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> IdempotencyKey {
        IdempotencyKey {
            organization_id: "org-1".to_string(),
            resource_id: "res-2".to_string(),
            action: "create".to_string(),
            nonce: "abc123".to_string(),
        }
    }

    #[test]
    fn encode_parse_roundtrip() {
        let key = sample();
        let encoded = key.encode();
        let parsed = IdempotencyKey::parse(&encoded).expect("parse must succeed");
        assert_eq!(key, parsed);
    }

    #[test]
    fn serde_roundtrip_is_string() {
        let key = sample();
        let json = serde_json::to_string(&key).expect("serialize");
        // Wire format must be a plain JSON string, not an object
        assert!(json.starts_with('"'), "expected JSON string, got: {json}");
        let back: IdempotencyKey = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(key, back);
    }

    #[test]
    fn parse_empty_segment_rejected() {
        let result = IdempotencyKey::parse("org-1::create:abc");
        assert!(matches!(result, Err(IdempotencyParseError::EmptySegment)));
    }

    #[test]
    fn parse_bad_segment_count_rejected() {
        let result = IdempotencyKey::parse("org-1:res-2:create");
        assert!(matches!(
            result,
            Err(IdempotencyParseError::BadSegmentCount)
        ));
    }

    #[test]
    fn parse_too_many_segments_in_nonce_ok() {
        // nonce itself may contain colons — splitn(4) keeps the rest in the last segment
        let key = IdempotencyKey {
            organization_id: "org-1".to_string(),
            resource_id: "res-2".to_string(),
            action: "create".to_string(),
            nonce: "nonce:with:colons".to_string(),
        };
        let encoded = key.encode();
        let parsed = IdempotencyKey::parse(&encoded).expect("parse must succeed");
        assert_eq!(key, parsed);
    }
}
