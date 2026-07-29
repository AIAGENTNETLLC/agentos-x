//! Write / control audit envelope for industrial traceability.

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlAudit {
    pub schema: String,
    pub op: String,
    pub package_id: Option<String>,
    pub device_id: String,
    pub tag: Option<String>,
    pub actor_group: Option<String>,
    pub correlation_id: Option<String>,
    pub applied: Option<bool>,
    pub mode: String,
    pub transport: String,
    pub ts: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ControlAudit {
    pub fn write_event(
        device_id: &str,
        tag: &str,
        actor_group: Option<&str>,
        correlation_id: &str,
        value: &Value,
        applied: bool,
        mode: &str,
        transport: &str,
        error: Option<&str>,
    ) -> Self {
        Self {
            schema: "agpk.edge.audit.v1".into(),
            op: "write".into(),
            package_id: None,
            device_id: device_id.into(),
            tag: Some(tag.into()),
            actor_group: actor_group.map(|s| s.to_string()),
            correlation_id: Some(correlation_id.into()),
            applied: Some(applied),
            mode: mode.into(),
            transport: transport.into(),
            ts: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            value: Some(value.clone()),
            error: error.map(|s| s.to_string()),
        }
    }

    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(json!({}))
    }
}
