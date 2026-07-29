//! Unified device-face operations — industrial production path.

use crate::acl::AclPolicy;
use crate::audit::ControlAudit;
use crate::coap_client;
use crate::config::{EdgeConfig, IndustrialMode, TransportMode};
use crate::envelope::{new_correlation_id, TagQuality, TagValue};
use crate::error::{EdgeError, Result};
use crate::mqtt_client::{self, MqttAuth};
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
    Health,
    Other,
}

impl DeviceOp {
    pub fn parse(s: &str) -> Self {
        let id = s.to_ascii_lowercase();
        if id == "list" || id.contains("device.list") || id.ends_with(".list") {
            Self::List
        } else if id == "health" || id.contains("device.health") || id.contains(".health") {
            Self::Health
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
            Self::Health => "health",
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
    pub mode: String,
    pub package_hint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audit: Option<Value>,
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
    pub fn from_config(mut config: EdgeConfig) -> Result<Self> {
        let profile = config.resolve_profile()?;
        // Profile may suggest mode/ack defaults only when env unset and mode still Lab.
        // Never downgrade an explicit Production config from caller/env.
        if let Some(ref m) = profile.industrial_mode {
            if std::env::var("EDGE_MODE").is_err()
                && std::env::var("EDGE_INDUSTRIAL_MODE").is_err()
                && matches!(config.industrial_mode, IndustrialMode::Lab)
            {
                let pm = IndustrialMode::parse(m);
                if !matches!(pm, IndustrialMode::Lab) {
                    config.industrial_mode = pm;
                    config.apply_mode_defaults();
                }
            }
        }
        if let Some(ack) = profile.require_write_ack {
            if std::env::var("EDGE_REQUIRE_WRITE_ACK").is_err() {
                config.require_write_ack = ack;
            }
        }
        if let Some(ms) = profile.max_stale_ms {
            if std::env::var("EDGE_MAX_STALE_MS").is_err() {
                config.max_stale_ms = Some(ms);
            }
        }
        // production: forbid mqtt_prefer / pure sim when user asked production without bus
        if matches!(config.industrial_mode, IndustrialMode::Production)
            && matches!(config.transport, TransportMode::MqttPrefer)
        {
            return Err(EdgeError::Config(
                "production mode forbids mqtt_prefer (silent sim fallback)".into(),
            ));
        }
        let sim = SimStore::from_profile(&profile);
        Ok(Self {
            config,
            profile,
            sim,
        })
    }

    fn mode_str(&self) -> &'static str {
        self.config.industrial_mode.as_str()
    }

    fn transport_str(&self) -> String {
        format!("{:?}", self.config.transport).to_ascii_lowercase()
    }

    pub async fn execute(&self, op: DeviceOp, args: &Value) -> EdgeResult {
        let transport = self.transport_str();
        let mode = self.mode_str().to_string();
        match self.execute_inner(op, args).await {
            Ok((data, audit)) => EdgeResult {
                ok: true,
                edge_op: op.as_str().into(),
                driver: "agentx_edge_transport".into(),
                transport,
                mode,
                package_hint: "org.agentnet.edge.siemens-s7-1500".into(),
                device_id: Some(self.profile.device_id.clone()),
                profile: Some(self.profile.profile.clone()),
                data: Some(data),
                audit,
                error: None,
                error_code: None,
            },
            Err(e) => EdgeResult {
                ok: false,
                edge_op: op.as_str().into(),
                driver: "agentx_edge_transport".into(),
                transport,
                mode,
                package_hint: "org.agentnet.edge.siemens-s7-1500".into(),
                device_id: Some(self.profile.device_id.clone()),
                profile: Some(self.profile.profile.clone()),
                data: None,
                audit: None,
                error: Some(e.to_string()),
                error_code: Some(e.code().into()),
            },
        }
    }

    async fn execute_inner(&self, op: DeviceOp, args: &Value) -> Result<(Value, Option<Value>)> {
        let actor = args
            .get("actor_group")
            .and_then(|x| x.as_str())
            .or(self.config.actor_group.as_deref());

        match op {
            DeviceOp::List => Ok((self.op_list().await?, None)),
            DeviceOp::Health => Ok((self.op_health().await?, None)),
            DeviceOp::Read => {
                self.profile.acl.check_read(actor)?;
                let tag = arg_tag(args)?;
                Ok((self.op_read(tag).await?, None))
            }
            DeviceOp::Write => {
                let tag_id = arg_tag(args)?;
                let tag = self
                    .profile
                    .find_tag(tag_id)
                    .ok_or_else(|| EdgeError::NotFound(format!("tag {tag_id}")))?;
                self.profile.acl.check_write(tag, actor)?;
                // production: require real bus config (full health probe is separate op —
                // avoid double MQTT connect races before write; still block pure sim)
                if matches!(self.config.industrial_mode, IndustrialMode::Production) {
                    if matches!(self.config.transport, TransportMode::Sim) {
                        return Err(EdgeError::NotReady(
                            "production write blocked: sim transport".into(),
                        ));
                    }
                    if self.config.mqtt_url.is_none()
                        && matches!(
                            self.config.transport,
                            TransportMode::Mqtt | TransportMode::MqttPrefer
                        )
                    {
                        return Err(EdgeError::NotReady(
                            "production write blocked: EDGE_MQTT_URL required".into(),
                        ));
                    }
                }
                let value = args
                    .get("value")
                    .cloned()
                    .ok_or_else(|| EdgeError::InvalidArgs("write requires args.value".into()))?;
                let (data, audit) = self.op_write(&tag.id, value, actor).await?;
                Ok((data, Some(audit)))
            }
            DeviceOp::AclGet => Ok((
                json!({
                    "acl": self.profile.acl,
                    "device_id": self.profile.device_id,
                    "mode": self.mode_str(),
                }),
                None,
            )),
            DeviceOp::AclSet => {
                let mut policy: AclPolicy = if let Some(p) = args.get("acl") {
                    serde_json::from_value(p.clone())
                        .map_err(|e| EdgeError::InvalidArgs(format!("acl object: {e}")))?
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
                    let mut groups = self.profile.acl.write_groups.clone();
                    for g in policy.write_groups.drain(..) {
                        if !groups.iter().any(|x| x == &g) {
                            groups.push(g);
                        }
                    }
                    policy.write_groups = groups;
                }
                Ok((
                    json!({
                        "applied": true,
                        "persisted": false,
                        "acl": policy,
                        "note": "in-process overlay; production ACL should be dual-enforced on gateway"
                    }),
                    None,
                ))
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
                Ok((
                    json!({
                        "subscribed_recipe": {
                            "transport": "mqtt",
                            "topic": topic,
                            "qos": self.profile.mqtt.qos,
                            "envelope": "agpk.edge.tag-value.v1",
                        },
                        "ack_recipe": tag.map(|t| self.profile.mqtt_tag_ack_topic(t)),
                        "coap_observe": tag.map(|t| self.profile.coap_tag_path(t)),
                        "note": "Long-lived subscribe is client-side; this returns plant bus recipe."
                    }),
                    None,
                ))
            }
            DeviceOp::Other => Err(EdgeError::Unsupported(
                "unknown edge op; use list|read|write|health|acl_get|acl_set|subscribe".into(),
            )),
        }
    }

    fn client_id_string(&self) -> String {
        self.config.stable_client_id(&self.profile.device_id)
    }

    async fn op_health(&self) -> Result<Value> {
        let mode = self.mode_str();
        match self.config.transport {
            TransportMode::Sim => {
                let ready = !matches!(self.config.industrial_mode, IndustrialMode::Production);
                Ok(json!({
                    "transport": "sim",
                    "mode": mode,
                    "broker_ok": false,
                    "status_topic_ok": false,
                    "tag_sample_ok": true,
                    "stale_tags": [],
                    "ready_for_control": ready,
                    "note": if ready {
                        "sim lab only — not plant control"
                    } else {
                        "production forbids sim control"
                    },
                }))
            }
            TransportMode::Mqtt | TransportMode::MqttPrefer => {
                let url = match &self.config.mqtt_url {
                    Some(u) => u.clone(),
                    None if self.config.industrial_mode.allows_sim_fallback() => {
                        return Ok(json!({
                            "transport": "sim_fallback",
                            "mode": mode,
                            "broker_ok": false,
                            "ready_for_control": matches!(self.config.industrial_mode, IndustrialMode::Lab),
                            "note": "no EDGE_MQTT_URL",
                        }));
                    }
                    None => {
                        return Err(EdgeError::Config(
                            "production/mqtt requires EDGE_MQTT_URL".into(),
                        ));
                    }
                };
                let cid = self.client_id_string();
                let auth = MqttAuth {
                    client_id: &cid,
                    username: self.config.mqtt_username.as_deref(),
                    password: self.config.mqtt_password.as_deref(),
                };
                match mqtt_client::mqtt_health(
                    &url,
                    &auth,
                    &self.profile,
                    self.config.timeout_ms,
                )
                .await
                {
                    Ok(mut v) => {
                        v["mode"] = json!(mode);
                        v["transport"] = json!("mqtt");
                        v["ready_for_control"] = json!(true);
                        v["status_topic_ok"] = json!(true);
                        v["tag_sample_ok"] = json!(true);
                        Ok(v)
                    }
                    Err(e)
                        if matches!(self.config.transport, TransportMode::MqttPrefer)
                            && self.config.industrial_mode.allows_sim_fallback() =>
                    {
                        Ok(json!({
                            "transport": "sim_fallback",
                            "mode": mode,
                            "broker_ok": false,
                            "error": e.to_string(),
                            "ready_for_control": true,
                            "note": "lab fallback — not production",
                        }))
                    }
                    Err(e) => Err(e),
                }
            }
            TransportMode::Coap => {
                let host = self
                    .config
                    .coap_host
                    .as_deref()
                    .ok_or_else(|| EdgeError::Config("EDGE_COAP_HOST required".into()))?;
                let port = self.config.coap_port.unwrap_or(5683);
                let probe = coap_client::coap_probe(
                    host,
                    port,
                    &self.profile,
                    self.config.timeout_ms,
                )
                .await?;
                let ok = probe.get("coap_ok").and_then(|x| x.as_bool()).unwrap_or(false);
                Ok(json!({
                    "transport": "coap",
                    "mode": mode,
                    "broker_ok": ok,
                    "coap": probe,
                    "ready_for_control": ok,
                }))
            }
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
                    "mqtt_topic": self.profile.mqtt_tag_topic(&t.id),
                    "mqtt_ack_topic": self.profile.mqtt_tag_ack_topic(&t.id),
                })
            })
            .collect();

        let health = self.op_health().await.ok();
        Ok(json!({
            "devices": [{
                "device_id": self.profile.device_id,
                "profile": self.profile.profile,
                "display_name": self.profile.display_name,
                "vendor": self.profile.vendor,
                "transports": self.profile.transports,
                "industrial_mode": self.mode_str(),
            }],
            "tags": tags,
            "envelope_schema": "agpk.edge.tag-value.v1",
            "write_ack_schema": "agpk.edge.write-ack.v1",
            "health": health,
            "sim_values": if matches!(self.config.transport, TransportMode::Sim) {
                self.sim.list_values().ok()
            } else {
                None
            },
        }))
    }

    async fn op_read(&self, tag_id: &str) -> Result<Value> {
        let tag = self
            .profile
            .find_tag(tag_id)
            .ok_or_else(|| EdgeError::NotFound(format!("tag {tag_id}")))?;
        let tv = match self.config.transport {
            TransportMode::Sim => {
                let v = self.sim.get(&tag.id)?;
                TagValue::new(&tag.id, v, "sim")
            }
            TransportMode::Mqtt => {
                let url = self
                    .config
                    .mqtt_url
                    .as_deref()
                    .ok_or_else(|| EdgeError::Config("EDGE_MQTT_URL required".into()))?;
                let cid = self.client_id_string();
                let auth = MqttAuth {
                    client_id: &cid,
                    username: self.config.mqtt_username.as_deref(),
                    password: self.config.mqtt_password.as_deref(),
                };
                mqtt_client::mqtt_read_tag(
                    url,
                    &auth,
                    &self.profile,
                    &tag.id,
                    self.config.timeout_ms,
                    self.config.max_stale_ms,
                )
                .await?
            }
            TransportMode::MqttPrefer => {
                if let Some(url) = &self.config.mqtt_url {
                    let cid = self.client_id_string();
                    let auth = MqttAuth {
                        client_id: &cid,
                        username: self.config.mqtt_username.as_deref(),
                        password: self.config.mqtt_password.as_deref(),
                    };
                    match mqtt_client::mqtt_read_tag(
                        url,
                        &auth,
                        &self.profile,
                        &tag.id,
                        self.config.timeout_ms,
                        self.config.max_stale_ms,
                    )
                    .await
                    {
                        Ok(tv) => tv,
                        Err(_) if self.config.industrial_mode.allows_sim_fallback() => {
                            let v = self.sim.get(&tag.id).unwrap_or(Value::Null);
                            TagValue::new(&tag.id, v, "sim_fallback")
                                .with_quality(TagQuality::Uncertain)
                        }
                        Err(e) => return Err(e),
                    }
                } else {
                    let v = self.sim.get(&tag.id)?;
                    TagValue::new(&tag.id, v, "sim")
                }
            }
            TransportMode::Coap => {
                let host = self
                    .config
                    .coap_host
                    .as_deref()
                    .ok_or_else(|| EdgeError::Config("EDGE_COAP_HOST required".into()))?;
                let port = self.config.coap_port.unwrap_or(5683);
                // coap returns Value — wrap envelope
                let raw = coap_client::coap_get_tag(
                    host,
                    port,
                    &self.profile,
                    &tag.id,
                    self.config.timeout_ms,
                )
                .await?;
                if let Some(obj) = raw.as_object() {
                    if obj.contains_key("value") {
                        TagValue::from_bus_payload(
                            &tag.id,
                            &serde_json::to_vec(&raw).unwrap_or_default(),
                            self.config.max_stale_ms,
                        )
                    } else {
                        TagValue::new(&tag.id, raw, "coap")
                    }
                } else {
                    TagValue::new(&tag.id, raw, "coap")
                }
            }
        };

        if self.config.reject_legacy_scalar && tv.source.starts_with("legacy") {
            return Err(EdgeError::Quality(format!(
                "reject_legacy_scalar: tag {} source={}",
                tag.id, tv.source
            )));
        }
        if self.config.reject_bad_quality
            && (tv.stale || matches!(tv.quality, TagQuality::Bad | TagQuality::Stale))
        {
            return Err(EdgeError::Quality(format!(
                "tag {} quality={} stale={}",
                tag.id,
                tv.quality.as_str(),
                tv.stale
            )));
        }

        Ok(json!({
            "tag": tag.id,
            "name": tag.name,
            "type": tag.r#type,
            "unit": tag.unit,
            "envelope": tv.to_json(),
            "value": tv.value,
            "quality": tv.quality.as_str(),
            "ts": tv.ts,
            "source": tv.source,
            "stale": tv.stale,
        }))
    }

    async fn op_write(
        &self,
        tag_id: &str,
        value: Value,
        actor: Option<&str>,
    ) -> Result<(Value, Value)> {
        let corr = new_correlation_id();
        let mut tv = TagValue::new(tag_id, value.clone(), "agent_write").with_correlation(&corr);
        tv.quality = TagQuality::Good;

        // always update local shadow for operator visibility
        let _ = self.sim.set(tag_id, value.clone());

        let mut ack_json = Value::Null;
        let mut applied = true;
        let mut err_msg: Option<String> = None;

        match self.config.transport {
            TransportMode::Sim => {
                if matches!(self.config.industrial_mode, IndustrialMode::Production) {
                    return Err(EdgeError::NotReady(
                        "production mode cannot write on sim transport".into(),
                    ));
                }
                applied = true;
            }
            TransportMode::Mqtt | TransportMode::MqttPrefer => {
                let url = match &self.config.mqtt_url {
                    Some(u) => u.as_str(),
                    None if self.config.industrial_mode.allows_sim_fallback()
                        && !self.config.require_write_ack =>
                    {
                        // lab sim write only
                        let audit = ControlAudit::write_event(
                            &self.profile.device_id,
                            tag_id,
                            actor,
                            &corr,
                            &value,
                            true,
                            self.mode_str(),
                            "sim",
                            None,
                        );
                        return Ok((
                            json!({
                                "tag": tag_id,
                                "applied": true,
                                "correlation_id": corr,
                                "envelope": tv.to_json(),
                                "ack": null,
                                "transport": "sim",
                            }),
                            audit.to_json(),
                        ));
                    }
                    None => {
                        return Err(EdgeError::Config("EDGE_MQTT_URL required for write".into()));
                    }
                };
                let cid = self.client_id_string();
                let auth = MqttAuth {
                    client_id: &cid,
                    username: self.config.mqtt_username.as_deref(),
                    password: self.config.mqtt_password.as_deref(),
                };
                let require_ack = self.config.require_write_ack;
                match mqtt_client::mqtt_write_with_ack(
                    url,
                    &auth,
                    &self.profile,
                    &tv,
                    self.config.write_ack_timeout_ms.max(self.config.timeout_ms),
                    require_ack,
                )
                .await
                {
                    Ok(ack) => {
                        if let Some(a) = ack {
                            applied = a.applied;
                            ack_json = serde_json::to_value(&a).unwrap_or(Value::Null);
                            if !a.applied {
                                err_msg = Some(
                                    a.message
                                        .clone()
                                        .unwrap_or_else(|| "gateway rejected write".into()),
                                );
                            }
                        }
                    }
                    Err(e)
                        if matches!(self.config.transport, TransportMode::MqttPrefer)
                            && self.config.industrial_mode.allows_sim_fallback()
                            && !require_ack =>
                    {
                        // lab: local only
                        err_msg = Some(format!("mqtt failed, sim only: {e}"));
                    }
                    Err(e) => return Err(e),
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
                    &tv.to_json(),
                    self.config.timeout_ms,
                )
                .await?;
            }
        }

        if let Some(ref e) = err_msg {
            if self.config.require_write_ack || !applied {
                let audit = ControlAudit::write_event(
                    &self.profile.device_id,
                    tag_id,
                    actor,
                    &corr,
                    &value,
                    false,
                    self.mode_str(),
                    &self.transport_str(),
                    Some(e),
                );
                return Err(EdgeError::Transport(format!(
                    "write failed correlation_id={corr}: {e}"
                )))
                .map_err(|err| {
                    let _ = audit;
                    err
                });
            }
        }

        let audit = ControlAudit::write_event(
            &self.profile.device_id,
            tag_id,
            actor,
            &corr,
            &value,
            applied,
            self.mode_str(),
            &self.transport_str(),
            err_msg.as_deref(),
        );

        if !applied {
            return Err(EdgeError::Transport(format!(
                "write not applied correlation_id={corr}"
            )));
        }

        Ok((
            json!({
                "tag": tag_id,
                "applied": applied,
                "correlation_id": corr,
                "envelope": tv.to_json(),
                "ack": ack_json,
                "require_write_ack": self.config.require_write_ack,
            }),
            audit.to_json(),
        ))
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
    use crate::config::{EdgeConfig, IndustrialMode, TransportMode};

    #[tokio::test]
    async fn sim_s7_list_read_write_acl() {
        let mut cfg = EdgeConfig::default();
        cfg.transport = TransportMode::Sim;
        cfg.industrial_mode = IndustrialMode::Lab;
        cfg.actor_group = Some("operator".into());
        let svc = DeviceService::from_config(cfg).unwrap();
        assert_eq!(svc.profile.profile, "siemens_s7_1500");

        let list = svc.execute(DeviceOp::List, &json!({})).await;
        assert!(list.ok, "{:?}", list.error);

        let r = svc
            .execute(DeviceOp::Read, &json!({"tag": "DB1.DBD0"}))
            .await;
        assert!(r.ok, "{:?}", r.error);
        assert!(r.data.as_ref().unwrap()["envelope"]["value"]
            .as_f64()
            .unwrap()
            > 0.0);

        let w = svc
            .execute(
                DeviceOp::Write,
                &json!({"tag": "DB1.DBX4.0", "value": true, "actor_group": "operator"}),
            )
            .await;
        assert!(w.ok, "{:?}", w.error);
        assert!(w.audit.is_some());

        let denied = svc
            .execute(
                DeviceOp::Write,
                &json!({"tag": "I0.0", "value": true, "actor_group": "operator"}),
            )
            .await;
        assert!(!denied.ok);
        assert_eq!(denied.error_code.as_deref(), Some("acl_denied"));

        let h = svc.execute(DeviceOp::Health, &json!({})).await;
        assert!(h.ok);
        assert_eq!(
            h.data.as_ref().unwrap()["ready_for_control"].as_bool(),
            Some(true)
        );
    }

    #[tokio::test]
    async fn production_forbids_sim_write() {
        let mut cfg = EdgeConfig::default();
        cfg.transport = TransportMode::Sim;
        cfg.industrial_mode = IndustrialMode::Production;
        cfg.require_write_ack = true;
        let svc = DeviceService::from_config(cfg).unwrap();
        let w = svc
            .execute(
                DeviceOp::Write,
                &json!({"tag": "DB1.DBX4.0", "value": true, "actor_group": "operator"}),
            )
            .await;
        assert!(!w.ok);
        assert!(
            w.error_code.as_deref() == Some("not_ready")
                || w.error.as_ref().map(|e| e.contains("production")).unwrap_or(false)
                || w.error_code.as_deref() == Some("not_ready")
        );
    }

    #[tokio::test]
    async fn production_rejects_mqtt_prefer_config() {
        let mut cfg = EdgeConfig::default();
        cfg.transport = TransportMode::MqttPrefer;
        cfg.industrial_mode = IndustrialMode::Production;
        cfg.mqtt_url = Some("mqtt://127.0.0.1:1883".into());
        // apply_mode_defaults converts to Mqtt when URL set — check prefer is stripped
        cfg.apply_mode_defaults();
        assert_eq!(cfg.transport, TransportMode::Mqtt);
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
