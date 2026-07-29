//! Industrial tag value envelope — production telemetry contract.
//! Schema: `agpk.edge.tag-value.v1` / `agpk.edge.write-ack.v1`

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

pub const TAG_VALUE_SCHEMA: &str = "agpk.edge.tag-value.v1";
pub const WRITE_ACK_SCHEMA: &str = "agpk.edge.write-ack.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagQuality {
    Good,
    Uncertain,
    Bad,
    Stale,
}

impl TagQuality {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Good => "good",
            Self::Uncertain => "uncertain",
            Self::Bad => "bad",
            Self::Stale => "stale",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "good" | "ok" => Self::Good,
            "bad" | "error" => Self::Bad,
            "stale" => Self::Stale,
            _ => Self::Uncertain,
        }
    }

    pub fn is_usable(self) -> bool {
        matches!(self, Self::Good | Self::Uncertain)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagValue {
    pub schema: String,
    pub tag: String,
    pub value: Value,
    pub quality: TagQuality,
    pub ts: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(default)]
    pub stale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
}

impl TagValue {
    pub fn new(tag: impl Into<String>, value: Value, source: impl Into<String>) -> Self {
        Self {
            schema: TAG_VALUE_SCHEMA.into(),
            tag: tag.into(),
            value,
            quality: TagQuality::Good,
            ts: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            source: source.into(),
            seq: None,
            stale: false,
            correlation_id: None,
        }
    }

    pub fn with_quality(mut self, q: TagQuality) -> Self {
        self.quality = q;
        self
    }

    pub fn with_correlation(mut self, id: impl Into<String>) -> Self {
        self.correlation_id = Some(id.into());
        self
    }

    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(json!({}))
    }

    /// Parse bus payload: full envelope or legacy bare scalar.
    pub fn from_bus_payload(tag: &str, payload: &[u8], max_stale_ms: Option<u64>) -> Self {
        let text = String::from_utf8_lossy(payload);
        let trimmed = text.trim();
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            if let Some(obj) = v.as_object() {
                if obj.contains_key("value")
                    || obj.get("schema").and_then(|s| s.as_str()) == Some(TAG_VALUE_SCHEMA)
                {
                    let value = obj.get("value").cloned().unwrap_or(Value::Null);
                    let quality = obj
                        .get("quality")
                        .and_then(|q| q.as_str())
                        .map(TagQuality::parse)
                        .unwrap_or(TagQuality::Good);
                    let ts = obj
                        .get("ts")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                        .to_string();
                    let ts = if ts.is_empty() {
                        Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                    } else {
                        ts
                    };
                    let source = obj
                        .get("source")
                        .and_then(|s| s.as_str())
                        .unwrap_or("gateway")
                        .to_string();
                    let seq = obj.get("seq").and_then(|s| s.as_u64());
                    let mut tv = TagValue {
                        schema: TAG_VALUE_SCHEMA.into(),
                        tag: tag.into(),
                        value,
                        quality,
                        ts: ts.clone(),
                        source,
                        seq,
                        stale: obj.get("stale").and_then(|s| s.as_bool()).unwrap_or(false),
                        correlation_id: obj
                            .get("correlation_id")
                            .and_then(|c| c.as_str())
                            .map(|s| s.to_string()),
                    };
                    if let Some(max_ms) = max_stale_ms {
                        if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(&tv.ts) {
                            let age = Utc::now()
                                .signed_duration_since(parsed.with_timezone(&Utc))
                                .num_milliseconds();
                            if age > max_ms as i64 {
                                tv.stale = true;
                                tv.quality = TagQuality::Stale;
                            }
                        }
                    }
                    return tv;
                }
                // object but not envelope — treat whole object as value
                return TagValue::new(tag, v, "legacy_object").with_quality(TagQuality::Uncertain);
            }
            // bare JSON scalar
            return TagValue::new(tag, v, "legacy_scalar").with_quality(TagQuality::Uncertain);
        }
        // raw string
        TagValue::new(tag, Value::String(trimmed.to_string()), "legacy_text")
            .with_quality(TagQuality::Uncertain)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WriteAck {
    pub schema: String,
    pub tag: String,
    pub correlation_id: String,
    pub applied: bool,
    pub ts: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plc_result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl WriteAck {
    pub fn parse(payload: &[u8]) -> Option<Self> {
        serde_json::from_slice(payload).ok()
    }

    pub fn ok(tag: &str, correlation_id: &str) -> Self {
        Self {
            schema: WRITE_ACK_SCHEMA.into(),
            tag: tag.into(),
            correlation_id: correlation_id.into(),
            applied: true,
            ts: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            plc_result: Some("ok".into()),
            message: None,
        }
    }
}

pub fn new_correlation_id() -> String {
    Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_envelope() {
        let raw = br#"{"schema":"agpk.edge.tag-value.v1","tag":"DB1.DBD0","value":12.5,"quality":"good","ts":"2026-07-29T00:00:00.000Z","source":"gateway"}"#;
        let tv = TagValue::from_bus_payload("DB1.DBD0", raw, None);
        assert_eq!(tv.quality, TagQuality::Good);
        assert_eq!(tv.value.as_f64(), Some(12.5));
    }

    #[test]
    fn parse_legacy_scalar() {
        let tv = TagValue::from_bus_payload("DB1.DBD0", b"12.5", None);
        assert_eq!(tv.quality, TagQuality::Uncertain);
        assert_eq!(tv.source, "legacy_scalar");
    }
}
