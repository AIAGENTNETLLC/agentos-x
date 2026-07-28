//! Unified device-face operations for AGPK invoke.

use crate::acl::AclPolicy;
use crate::coap_client;
use crate::config::{EdgeConfig, TransportMode};
use crate::error::{EdgeError, Result};
use crate::mqtt_client;
use crate::profiles::DeviceProfile;
use crate::sim::SimStore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceOp {
    List,
    Read,
    Write,
    AclGet,
    AclSet,
    Subscribe,
    Other,
}

impl DeviceOp {
    pub fn parse(s: &str) -> Self {
        let id = s.to_ascii_lowercase();
        if id == "list" || id.contains("device.list") || id.ends_with(".list") {
            Self::List
        } else if id == "acl_set" || id.contains("acl.set") || id.contains("acl_set") {
            Self::AclSet
        } else if id == "acl_get" || id.contains("acl.get") || id.contains("acl_get") {
            Self::AclGet
        } else if id == "subscribe" || id.contains("subscribe") || id.contains("stream") {
            Self::Subscribe
        } else if id == "write" || id.contains("device.write") || id.contains("actuate") {
            Self::Write
        } else if id == "read" || id.contains("device.read") || id.contains("telemetry") {
            Self::Read
        } else {
            Self::Other
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Read => "read",
            Self::Write => "write",
            Self::AclGet => "acl_get",
            Self::AclSet => "acl_set",
            Self::Subscribe => "subscribe",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EdgeResult {
    pub ok: bool,
    pub edge_op: String,
    pub driver: String,
    pub transport: String,
    pub package_hint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

impl EdgeResult {
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(json!({"ok": false}))
    }
}

pub struct DeviceService {
    pub config: EdgeConfig,
    pub profile: DeviceProfile,
    sim: SimStore,
}

impl DeviceService {
    pub fn from_config(config: EdgeConfig) -> Result<Self> {
        let profile = config.resolve_profile()?;
        let sim = SimStore::from_profile(&profile);
        Ok(Self {
            config,
            profile,
            sim,
        })
    }

    pub async fn execute(&self, op: DeviceOp, args: &Value) -> EdgeResult {
        let transport = format!("{:?}", self.config.transport).to_ascii_lowercase();
        match self.execute_inner(op, args).await {
            Ok(data) => EdgeResult {
                ok: true,
                edge_op: op.as_str().into(),
                driver: "agentx_edge_transport".into(),
                transport,
                package_hint: "org.agentnet.edge.siemens-s7-1500".into(),
                device_id: Some(self.profile.device_id.clone()),
                profile: Some(self.profile.profile.clone()),
                data: Some(data),
                error: None,
                error_code: None,
            },
            Err(e) => EdgeResult {
                ok: false,
                edge_op: op.as_str().into(),
                driver: "agentx_edge_transport".into(),
                transport,
                package_hint: "org.agentnet.edge.siemens-s7-1500".into(),
                device_id: Some(self.profile.device_id.clone()),
                profile: Some(self.profile.profile.clone()),
                data: None,
                error: Some(e.to_string()),
                error_code: Some(e.code().into()),
            },
        }
    }

    async fn execute_inner(&self, op: DeviceOp, args: &Value) -> Result<Value> {
        let actor = args
            .get("actor_group")
            .and_then(|x| x.as_str())
            .or(self.config.actor_group.as_deref());

        match op {
            DeviceOp::List => self.op_list().await,
            DeviceOp::Read => {
                self.profile.acl.check_read(actor)?;
                let tag = arg_tag(args)?;
                self.op_read(tag).await
            }
            DeviceOp::Write => {
                let tag_id = arg_tag(args)?;
                let tag = self
                    .profile
                    .find_tag(tag_id)
                    .ok_or_else(|| EdgeError::NotFound(format!("tag {tag_id}")))?;
                self.profile.acl.check_write(tag, actor)?;
                let value = args
                    .get("value")
                    .cloned()
                    .ok_or_else(|| EdgeError::InvalidArgs("write requires args.value".into()))?;
                self.op_write(&tag.id, value).await
            }
            DeviceOp::AclGet => Ok(json!({
                "acl": self.profile.acl,
                "device_id": self.profile.device_id,
            })),
            DeviceOp::AclSet => {
                // Runtime policy overlay only for this process (not persisted unless args.persist).
                let mut policy: AclPolicy = if let Some(p) = args.get("acl") {
                    serde_json::from_value(p.clone()).map_err(|e| {
                        EdgeError::InvalidArgs(format!("acl object: {e}"))
                    })?
                } else {
                    return Err(EdgeError::InvalidArgs(
                        "acl_set requires args.acl object".into(),
                    ));
                };
                if args
                    .get("merge")
                    .and_then(|m| m.as_bool())
                    .unwrap_or(true)
                {
                    // merge write_groups
                    let mut groups = self.profile.acl.write_groups.clone();
                    for g in policy.write_groups.drain(..) {
                        if !groups.iter().any(|x| x == &g) {
                            groups.push(g);
                        }
                    }
                    policy.write_groups = groups;
                }
                Ok(json!({
                    "applied": true,
                    "persisted": false,
                    "acl": policy,
                    "note": "in-process overlay; ship durable ACL via package config + reinstall or control-plane"
                }))
            }
            DeviceOp::Subscribe => {
                let tag = args
                    .get("tag")
                    .or_else(|| args.get("tag_id"))
                    .and_then(|x| x.as_str());
                let topic = if let Some(t) = tag {
                    self.profile.mqtt_tag_topic(t)
                } else {
                    format!("{}/#", self.profile.mqtt.topic_prefix)
                };
                Ok(json!({
                    "subscribed_recipe": {
                        "transport": "mqtt",
                        "topic": topic,
                        "qos": self.profile.mqtt.qos,
                    },
                    "coap_observe": tag.map(|t| self.profile.coap_tag_path(t)),
                    "note": "Long-lived subscribe is broker-side; this invoke returns the agent subscription recipe (and may probe once in mqtt mode)."
                }))
            }
            DeviceOp::Other => Err(EdgeError::Unsupported(format!(
                "unknown edge op; use list|read|write|acl_get|acl_set|subscribe"
            ))),
        }
    }

    async fn op_list(&self) -> Result<Value> {
        let tags: Vec<Value> = self
            .profile
            .tags
            .iter()
            .map(|t| {
                json!({
                    "id": t.id,
                    "name": t.name,
                    "type": t.r#type,
                    "access": t.access,
                    "unit": t.unit,
                    "description": t.description,
                })
            })
            .collect();

        let mut out = json!({
            "devices": [{
                "device_id": self.profile.device_id,
                "profile": self.profile.profile,
                "display_name": self.profile.display_name,
                "vendor": self.profile.vendor,
                "transports": self.profile.transports,
            }],
            "tags": tags,
            "sim_values": self.sim.list_values()?,
        });

        match self.config.transport {
            TransportMode::Mqtt | TransportMode::MqttPrefer => {
                if let Some(url) = &self.config.mqtt_url {
                    match mqtt_client::mqtt_probe(
                        url,
                        self.config.mqtt_client_id.as_deref(),
                        &self.profile,
                        self.config.timeout_ms,
                    )
                    .await
                    {
                        Ok(v) => out["mqtt"] = v,
                        Err(e) if matches!(self.config.transport, TransportMode::MqttPrefer) => {
                            out["mqtt"] = json!({"broker_ok": false, "error": e.to_string(), "fallback": "sim"});
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            TransportMode::Coap => {
                let host = self
                    .config
                    .coap_host
                    .as_deref()
                    .ok_or_else(|| EdgeError::Config("EDGE_COAP_HOST required".into()))?;
                let port = self.config.coap_port.unwrap_or(5683);
                out["coap"] = coap_client::coap_probe(
                    host,
                    port,
                    &self.profile,
                    self.config.timeout_ms,
                )
                .await?;
            }
            TransportMode::Sim => {
                out["transport"] = json!("sim");
            }
        }
        Ok(out)
    }

    async fn op_read(&self, tag_id: &str) -> Result<Value> {
        let tag = self
            .profile
            .find_tag(tag_id)
            .ok_or_else(|| EdgeError::NotFound(format!("tag {tag_id}")))?;
        let value = match self.config.transport {
            TransportMode::Sim => self.sim.get(&tag.id)?,
            TransportMode::Mqtt => {
                let url = self
                    .config
                    .mqtt_url
                    .as_deref()
                    .ok_or_else(|| EdgeError::Config("EDGE_MQTT_URL required".into()))?;
                match mqtt_client::mqtt_read_tag(
                    url,
                    self.config.mqtt_client_id.as_deref(),
                    &self.profile,
                    &tag.id,
                    self.config.timeout_ms,
                )
                .await
                {
                    Ok(v) => v,
                    Err(_) => {
                        // fall back to last sim / local if retained missing
                        self.sim.get(&tag.id)?
                    }
                }
            }
            TransportMode::MqttPrefer => {
                if let Some(url) = &self.config.mqtt_url {
                    mqtt_client::mqtt_read_tag(
                        url,
                        self.config.mqtt_client_id.as_deref(),
                        &self.profile,
                        &tag.id,
                        self.config.timeout_ms,
                    )
                    .await
                    .unwrap_or_else(|_| self.sim.get(&tag.id).unwrap_or(Value::Null))
                } else {
                    self.sim.get(&tag.id)?
                }
            }
            TransportMode::Coap => {
                let host = self
                    .config
                    .coap_host
                    .as_deref()
                    .ok_or_else(|| EdgeError::Config("EDGE_COAP_HOST required".into()))?;
                let port = self.config.coap_port.unwrap_or(5683);
                coap_client::coap_get_tag(
                    host,
                    port,
                    &self.profile,
                    &tag.id,
                    self.config.timeout_ms,
                )
                .await?
            }
        };
        Ok(json!({
            "tag": tag.id,
            "name": tag.name,
            "type": tag.r#type,
            "value": value,
            "unit": tag.unit,
        }))
    }

    async fn op_write(&self, tag_id: &str, value: Value) -> Result<Value> {
        // Always update sim shadow
        let _ = self.sim.set(tag_id, value.clone());

        match self.config.transport {
            TransportMode::Sim => {}
            TransportMode::Mqtt | TransportMode::MqttPrefer => {
                if let Some(url) = &self.config.mqtt_url {
                    let r = mqtt_client::mqtt_publish_tag(
                        url,
                        self.config.mqtt_client_id.as_deref(),
                        &self.profile,
                        tag_id,
                        &value,
                        self.config.timeout_ms,
                    )
                    .await;
                    if let Err(e) = r {
                        if matches!(self.config.transport, TransportMode::Mqtt) {
                            return Err(e);
                        }
                    }
                } else if matches!(self.config.transport, TransportMode::Mqtt) {
                    return Err(EdgeError::Config("EDGE_MQTT_URL required".into()));
                }
            }
            TransportMode::Coap => {
                let host = self
                    .config
                    .coap_host
                    .as_deref()
                    .ok_or_else(|| EdgeError::Config("EDGE_COAP_HOST required".into()))?;
                let port = self.config.coap_port.unwrap_or(5683);
                coap_client::coap_put_tag(
                    host,
                    port,
                    &self.profile,
                    tag_id,
                    &value,
                    self.config.timeout_ms,
                )
                .await?;
            }
        }
        Ok(json!({
            "tag": tag_id,
            "applied": true,
            "value": value,
        }))
    }
}

fn arg_tag(args: &Value) -> Result<&str> {
    args.get("tag")
        .or_else(|| args.get("tag_id"))
        .or_else(|| args.get("id"))
        .and_then(|x| x.as_str())
        .ok_or_else(|| EdgeError::InvalidArgs("requires args.tag / tag_id".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EdgeConfig;

    #[tokio::test]
    async fn sim_s7_list_read_write_acl() {
        let mut cfg = EdgeConfig::default();
        cfg.transport = TransportMode::Sim;
        cfg.actor_group = Some("operator".into());
        let svc = DeviceService::from_config(cfg).unwrap();
        assert_eq!(svc.profile.profile, "siemens_s7_1500");

        let list = svc.execute(DeviceOp::List, &json!({})).await;
        assert!(list.ok, "{:?}", list.error);
        let tags = list.data.as_ref().unwrap()["tags"].as_array().unwrap();
        assert!(tags.len() >= 4);

        let r = svc
            .execute(DeviceOp::Read, &json!({"tag": "DB1.DBD0"}))
            .await;
        assert!(r.ok, "{:?}", r.error);
        assert!(r.data.unwrap()["value"].as_f64().unwrap() > 0.0);

        let w = svc
            .execute(
                DeviceOp::Write,
                &json!({"tag": "DB1.DBX4.0", "value": true, "actor_group": "operator"}),
            )
            .await;
        assert!(w.ok, "{:?}", w.error);

        // estop deny write
        let denied = svc
            .execute(
                DeviceOp::Write,
                &json!({"tag": "I0.0", "value": true, "actor_group": "operator"}),
            )
            .await;
        assert!(!denied.ok);
        assert_eq!(denied.error_code.as_deref(), Some("acl_denied"));

        let acl = svc.execute(DeviceOp::AclGet, &json!({})).await;
        assert!(acl.ok);
    }

    #[tokio::test]
    async fn humanoid_profile_loads() {
        let mut cfg = EdgeConfig::default();
        cfg.profile = Some(DeviceProfile::humanoid_mcu_demo());
        let svc = DeviceService::from_config(cfg).unwrap();
        let r = svc
            .execute(DeviceOp::Read, &json!({"tag": "battery.pct"}))
            .await;
        assert!(r.ok, "{:?}", r.error);
    }
}
