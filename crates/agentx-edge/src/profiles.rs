use crate::acl::AclPolicy;
use crate::error::{EdgeError, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// One addressable tag / register on an edge device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagDef {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `bool` | `int` | `real` | `string` | `bytes`
    #[serde(default = "default_type")]
    pub r#type: String,
    /// `ro` | `rw` | `wo`
    #[serde(default = "default_access")]
    pub access: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Initial sim value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<serde_json::Value>,
}

fn default_type() -> String {
    "real".into()
}
fn default_access() -> String {
    "rw".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MqttMap {
    #[serde(default = "default_mqtt_prefix")]
    pub topic_prefix: String,
    #[serde(default = "default_qos")]
    pub qos: u8,
}

fn default_mqtt_prefix() -> String {
    "agentos/edge".into()
}
fn default_qos() -> u8 {
    1
}

impl Default for MqttMap {
    fn default() -> Self {
        Self {
            topic_prefix: default_mqtt_prefix(),
            qos: default_qos(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoapMap {
    #[serde(default = "default_coap_prefix")]
    pub path_prefix: String,
}

fn default_coap_prefix() -> String {
    "/edge".into()
}

impl Default for CoapMap {
    fn default() -> Self {
        Self {
            path_prefix: default_coap_prefix(),
        }
    }
}

/// Device profile loaded by edge packages (S7-1500, humanoid MCU, …).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceProfile {
    /// `siemens_s7_1500` | `humanoid_mcu` | vendor string
    pub profile: String,
    pub device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default)]
    pub transports: Vec<String>,
    #[serde(default)]
    pub tags: Vec<TagDef>,
    #[serde(default)]
    pub mqtt: MqttMap,
    #[serde(default)]
    pub coap: CoapMap,
    #[serde(default)]
    pub acl: AclPolicy,
    /// lab | sim | production — package may declare intended posture
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub industrial_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub require_write_ack: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_stale_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl DeviceProfile {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .map_err(|e| EdgeError::Config(format!("profile {}: {e}", path.display())))?;
        serde_json::from_str(&raw)
            .map_err(|e| EdgeError::Config(format!("profile parse: {e}")))
    }

    pub fn find_tag(&self, id_or_name: &str) -> Option<&TagDef> {
        self.tags.iter().find(|t| {
            t.id.eq_ignore_ascii_case(id_or_name)
                || t.name
                    .as_deref()
                    .map(|n| n.eq_ignore_ascii_case(id_or_name))
                    .unwrap_or(false)
        })
    }

    pub fn mqtt_tag_topic(&self, tag_id: &str) -> String {
        format!(
            "{}/tags/{}",
            self.mqtt.topic_prefix.trim_end_matches('/'),
            tag_id.replace('.', "_")
        )
    }

    /// Write acknowledgement topic for industrial confirm path.
    pub fn mqtt_tag_ack_topic(&self, tag_id: &str) -> String {
        format!("{}/ack", self.mqtt_tag_topic(tag_id))
    }

    pub fn mqtt_status_topic(&self) -> String {
        format!(
            "{}/status",
            self.mqtt.topic_prefix.trim_end_matches('/')
        )
    }

    pub fn coap_tag_path(&self, tag_id: &str) -> String {
        format!(
            "{}/tags/{}",
            self.coap.path_prefix.trim_end_matches('/'),
            tag_id.replace('.', "_")
        )
    }

    /// Official demo: Siemens SIMATIC S7-1500 via industrial edge MQTT/CoAP facade.
    pub fn siemens_s7_1500_demo() -> Self {
        Self {
            profile: "siemens_s7_1500".into(),
            device_id: "s1500-demo-01".into(),
            display_name: Some("Siemens SIMATIC S7-1500 (demo edge)".into()),
            transports: vec!["mqtt".into(), "coap".into()],
            vendor: Some("Siemens".into()),
            note: Some(
                "Industrial tag face via MQTT/CoAP gateway. Production: EDGE_MODE=production + broker + gateway write-ack. Not TIA Portal.".into(),
            ),
            industrial_mode: Some("lab".into()),
            require_write_ack: Some(false),
            max_stale_ms: Some(30_000),
            mqtt: MqttMap {
                topic_prefix: "agentos/edge/s7-1500/s1500-demo-01".into(),
                qos: 1,
            },
            coap: CoapMap {
                path_prefix: "/s7/1500/s1500-demo-01".into(),
            },
            acl: AclPolicy {
                write_groups: vec!["operator".into(), "engineer".into(), "admin".into()],
                read_groups: vec![],
                deny_write_tags: vec!["I0.0".into()], // estop hardware input — never write
                allow_write_without_group: false,
            },
            tags: vec![
                TagDef {
                    id: "DB1.DBD0".into(),
                    name: Some("line_speed".into()),
                    r#type: "real".into(),
                    access: "rw".into(),
                    unit: Some("m/min".into()),
                    description: Some("Conveyor line speed".into()),
                    default: Some(serde_json::json!(12.5)),
                },
                TagDef {
                    id: "DB1.DBX4.0".into(),
                    name: Some("motor_run".into()),
                    r#type: "bool".into(),
                    access: "rw".into(),
                    unit: None,
                    description: Some("Main motor run command".into()),
                    default: Some(serde_json::json!(false)),
                },
                TagDef {
                    id: "DB1.DBW6".into(),
                    name: Some("batch_count".into()),
                    r#type: "int".into(),
                    access: "rw".into(),
                    unit: Some("pcs".into()),
                    description: Some("Batch counter".into()),
                    default: Some(serde_json::json!(0)),
                },
                TagDef {
                    id: "I0.0".into(),
                    name: Some("estop".into()),
                    r#type: "bool".into(),
                    access: "ro".into(),
                    unit: None,
                    description: Some("Emergency stop input (read-only)".into()),
                    default: Some(serde_json::json!(false)),
                },
                TagDef {
                    id: "Q0.0".into(),
                    name: Some("beacon".into()),
                    r#type: "bool".into(),
                    access: "rw".into(),
                    unit: None,
                    description: Some("Tower light beacon".into()),
                    default: Some(serde_json::json!(false)),
                },
            ],
        }
    }

    /// Alternate profile: humanoid robot MCU (same stack, different tag map).
    pub fn humanoid_mcu_demo() -> Self {
        Self {
            profile: "humanoid_mcu".into(),
            device_id: "humanoid-mcu-01".into(),
            display_name: Some("Humanoid robot MCU (demo)".into()),
            transports: vec!["mqtt".into(), "coap".into()],
            vendor: Some("AgentNet sample".into()),
            note: Some("Joint telemetry + gait command surface over MQTT/CoAP.".into()),
            industrial_mode: Some("lab".into()),
            require_write_ack: Some(false),
            max_stale_ms: Some(10_000),
            mqtt: MqttMap {
                topic_prefix: "agentos/edge/humanoid/mcu-01".into(),
                qos: 1,
            },
            coap: CoapMap {
                path_prefix: "/humanoid/mcu-01".into(),
            },
            acl: AclPolicy {
                write_groups: vec!["operator".into(), "engineer".into(), "admin".into()],
                read_groups: vec![],
                deny_write_tags: vec!["safety.estop".into()],
                allow_write_without_group: false,
            },
            tags: vec![
                TagDef {
                    id: "joint.left_hip.angle".into(),
                    name: Some("left_hip".into()),
                    r#type: "real".into(),
                    access: "rw".into(),
                    unit: Some("rad".into()),
                    description: None,
                    default: Some(serde_json::json!(0.0)),
                },
                TagDef {
                    id: "joint.right_hip.angle".into(),
                    name: Some("right_hip".into()),
                    r#type: "real".into(),
                    access: "rw".into(),
                    unit: Some("rad".into()),
                    description: None,
                    default: Some(serde_json::json!(0.0)),
                },
                TagDef {
                    id: "gait.mode".into(),
                    name: Some("gait".into()),
                    r#type: "string".into(),
                    access: "rw".into(),
                    unit: None,
                    description: Some("idle|walk|stand".into()),
                    default: Some(serde_json::json!("idle")),
                },
                TagDef {
                    id: "safety.estop".into(),
                    name: Some("estop".into()),
                    r#type: "bool".into(),
                    access: "ro".into(),
                    unit: None,
                    description: Some("MCU safety estop latch".into()),
                    default: Some(serde_json::json!(false)),
                },
                TagDef {
                    id: "battery.pct".into(),
                    name: Some("battery".into()),
                    r#type: "real".into(),
                    access: "ro".into(),
                    unit: Some("%".into()),
                    description: None,
                    default: Some(serde_json::json!(87.0)),
                },
            ],
        }
    }
}
