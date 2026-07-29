//! Production-oriented MQTT transport for industrial tag bus.

use crate::envelope::{TagValue, WriteAck};
use crate::error::{EdgeError, Result};
use crate::profiles::DeviceProfile;
use rumqttc::{AsyncClient, Event, Incoming, MqttOptions, QoS};
use serde_json::Value;
use std::time::Duration;
use tokio::time::timeout;

pub struct MqttEndpoint {
    pub host: String,
    pub port: u16,
    pub use_tls_hint: bool,
}

/// Parse `mqtt://` / `mqtts://` / `host:port`.
pub fn parse_mqtt_url(url: &str, default_port: u16) -> Result<MqttEndpoint> {
    let s = url.trim();
    let use_tls_hint = s.starts_with("mqtts://") || s.starts_with("ssl://");
    let s = s
        .strip_prefix("mqtts://")
        .or_else(|| s.strip_prefix("mqtt://"))
        .or_else(|| s.strip_prefix("tcp://"))
        .or_else(|| s.strip_prefix("ssl://"))
        .unwrap_or(s);
    // strip path/query if any
    let s = s.split('/').next().unwrap_or(s);
    let (host, port) = if let Some((h, p)) = s.rsplit_once(':') {
        // IPv6 [addr]:port not handled fully — plant typically IPv4 hostnames
        let port: u16 = p
            .parse()
            .map_err(|_| EdgeError::Config(format!("bad mqtt port in {url}")))?;
        (h.trim_matches(|c| c == '[' || c == ']').to_string(), port)
    } else {
        (s.to_string(), if use_tls_hint { 8883 } else { default_port })
    };
    if host.is_empty() {
        return Err(EdgeError::Config("empty mqtt host".into()));
    }
    Ok(MqttEndpoint {
        host,
        port,
        use_tls_hint,
    })
}

pub struct MqttAuth<'a> {
    pub client_id: &'a str,
    pub username: Option<&'a str>,
    pub password: Option<&'a str>,
}

async fn connect(
    url: &str,
    auth: &MqttAuth<'_>,
    keep_alive: Duration,
) -> Result<(AsyncClient, rumqttc::EventLoop)> {
    let ep = parse_mqtt_url(url, 1883)?;
    if ep.use_tls_hint {
        // rumqttc 0.24 TLS needs feature wiring; fail closed with clear error for production
        return Err(EdgeError::Config(
            "mqtts:// TLS: set EDGE_MQTT_URL to mqtt:// behind local stunnel/proxy for now, or use plain LAN broker; native mqtts landing next".into(),
        ));
    }
    // One-shot CLI/invoke: unique client id + clean session to avoid broker kicking concurrent ops.
    let cid = format!(
        "{}-{}",
        auth.client_id,
        &uuid::Uuid::new_v4().to_string()[..8]
    );
    let mut opts = MqttOptions::new(cid, &ep.host, ep.port);
    opts.set_keep_alive(keep_alive);
    opts.set_clean_session(true);
    if let (Some(u), Some(p)) = (auth.username, auth.password) {
        opts.set_credentials(u, p);
    }
    let (client, eventloop) = AsyncClient::new(opts, 64);
    Ok((client, eventloop))
}

fn qos_of(profile: &DeviceProfile) -> QoS {
    match profile.mqtt.qos {
        0 => QoS::AtMostOnce,
        2 => QoS::ExactlyOnce,
        _ => QoS::AtLeastOnce,
    }
}

/// Publish tag value envelope (retained for telemetry mirror).
pub async fn mqtt_publish_tag(
    url: &str,
    auth: &MqttAuth<'_>,
    profile: &DeviceProfile,
    tag_value: &TagValue,
    timeout_ms: u64,
    retained: bool,
) -> Result<()> {
    let topic = profile.mqtt_tag_topic(&tag_value.tag);
    let payload = serde_json::to_vec(&tag_value.to_json())
        .map_err(|e| EdgeError::Transport(e.to_string()))?;
    let qos = qos_of(profile);
    let (client, mut eventloop) = connect(url, auth, Duration::from_secs(30)).await?;
    let fut = async {
        loop {
            match eventloop.poll().await {
                Ok(Event::Incoming(Incoming::ConnAck(_))) => {
                    client
                        .publish(&topic, qos, retained, payload.clone())
                        .await
                        .map_err(|e| EdgeError::Transport(format!("publish: {e}")))?;
                    for _ in 0..8 {
                        let _ = eventloop.poll().await;
                    }
                    return Ok(());
                }
                Ok(_) => continue,
                Err(e) => return Err(EdgeError::Transport(format!("mqtt: {e}"))),
            }
        }
    };
    timeout(Duration::from_millis(timeout_ms), fut)
        .await
        .map_err(|_| EdgeError::Timeout("mqtt publish".into()))?
}

/// Write + wait for ack on tags/<TAG>/ack matching correlation_id.
pub async fn mqtt_write_with_ack(
    url: &str,
    auth: &MqttAuth<'_>,
    profile: &DeviceProfile,
    tag_value: &TagValue,
    timeout_ms: u64,
    require_ack: bool,
) -> Result<Option<WriteAck>> {
    let tag = &tag_value.tag;
    let corr = tag_value
        .correlation_id
        .clone()
        .unwrap_or_else(|| "none".into());
    let topic = profile.mqtt_tag_topic(tag);
    let ack_topic = profile.mqtt_tag_ack_topic(tag);
    let payload = serde_json::to_vec(&tag_value.to_json())
        .map_err(|e| EdgeError::Transport(e.to_string()))?;
    let qos = qos_of(profile);
    let (client, mut eventloop) = connect(url, auth, Duration::from_secs(30)).await?;

    let fut = async {
        let mut published = false;
        let mut ack: Option<WriteAck> = None;
        loop {
            match eventloop.poll().await {
                Ok(Event::Incoming(Incoming::ConnAck(_))) => {
                    if require_ack {
                        client
                            .subscribe(&ack_topic, QoS::AtLeastOnce)
                            .await
                            .map_err(|e| EdgeError::Transport(format!("sub ack: {e}")))?;
                    }
                    client
                        .publish(&topic, qos, false, payload.clone())
                        .await
                        .map_err(|e| EdgeError::Transport(format!("publish write: {e}")))?;
                    published = true;
                    if !require_ack {
                        for _ in 0..5 {
                            let _ = eventloop.poll().await;
                        }
                        return Ok(None);
                    }
                }
                Ok(Event::Incoming(Incoming::Publish(p))) => {
                    if p.topic == ack_topic {
                        if let Some(a) = WriteAck::parse(&p.payload) {
                            if a.correlation_id == corr || corr == "none" {
                                ack = Some(a);
                                break;
                            }
                        }
                    }
                }
                Ok(_) => {
                    if published && !require_ack {
                        break;
                    }
                    continue;
                }
                Err(e) => return Err(EdgeError::Transport(format!("mqtt: {e}"))),
            }
        }
        if require_ack && ack.is_none() {
            return Err(EdgeError::Timeout(format!(
                "write_ack_timeout tag={tag} correlation_id={corr} topic={ack_topic}"
            )));
        }
        Ok(ack)
    };

    match timeout(Duration::from_millis(timeout_ms), fut).await {
        Ok(r) => r,
        Err(_) if require_ack => Err(EdgeError::Timeout(format!(
            "write_ack_timeout tag={tag} correlation_id={corr}"
        ))),
        Err(_) => Err(EdgeError::Timeout("mqtt write".into())),
    }
}

/// Subscribe and wait for one tag message; parse envelope.
pub async fn mqtt_read_tag(
    url: &str,
    auth: &MqttAuth<'_>,
    profile: &DeviceProfile,
    tag_id: &str,
    timeout_ms: u64,
    max_stale_ms: Option<u64>,
) -> Result<TagValue> {
    let topic = profile.mqtt_tag_topic(tag_id);
    let (client, mut eventloop) = connect(url, auth, Duration::from_secs(30)).await?;
    let fut = async {
        loop {
            match eventloop.poll().await {
                Ok(Event::Incoming(Incoming::ConnAck(_))) => {
                    client
                        .subscribe(&topic, QoS::AtLeastOnce)
                        .await
                        .map_err(|e| EdgeError::Transport(format!("subscribe: {e}")))?;
                }
                Ok(Event::Incoming(Incoming::Publish(p))) => {
                    if p.topic == topic {
                        return Ok(TagValue::from_bus_payload(tag_id, &p.payload, max_stale_ms));
                    }
                }
                Ok(_) => continue,
                Err(e) => return Err(EdgeError::Transport(format!("mqtt: {e}"))),
            }
        }
    };
    timeout(Duration::from_millis(timeout_ms), fut)
        .await
        .map_err(|_| {
            EdgeError::Timeout(format!(
                "mqtt read {tag_id} — no message on {topic} (prefer retained telemetry)"
            ))
        })?
}

/// Broker probe: ConnAck = healthy. Best-effort status retain publish.
pub async fn mqtt_health(
    url: &str,
    auth: &MqttAuth<'_>,
    profile: &DeviceProfile,
    timeout_ms: u64,
) -> Result<Value> {
    let status = profile.mqtt_status_topic();
    let body = serde_json::json!({
        "schema": "agpk.edge.status.v1",
        "ok": true,
        "device_id": profile.device_id,
        "profile": profile.profile,
        "state": "online",
        "ts": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    });
    let payload = serde_json::to_vec(&body).unwrap();
    let (client, mut eventloop) = connect(url, auth, Duration::from_secs(30)).await?;
    let tag_topics: Vec<String> = profile
        .tags
        .iter()
        .map(|t| profile.mqtt_tag_topic(&t.id))
        .collect();
    let ack_topics: Vec<String> = profile
        .tags
        .iter()
        .map(|t| profile.mqtt_tag_ack_topic(&t.id))
        .collect();
    let fut = async {
        // Drain until ConnAck; then try status publish but do not require puback drain.
        loop {
            match eventloop.poll().await {
                Ok(Event::Incoming(Incoming::ConnAck(ack))) => {
                    let _ = ack;
                    let published = client
                        .publish(&status, QoS::AtLeastOnce, true, payload.clone())
                        .await
                        .is_ok();
                    // brief flush
                    for _ in 0..3 {
                        let _ = tokio::time::timeout(Duration::from_millis(50), eventloop.poll()).await;
                    }
                    return Ok(serde_json::json!({
                        "broker_ok": true,
                        "status_topic": status,
                        "status_published": published,
                        "tag_topics": tag_topics,
                        "ack_topics": ack_topics,
                    }));
                }
                Ok(Event::Incoming(Incoming::Disconnect)) => {
                    return Err(EdgeError::Transport("mqtt health disconnect".into()));
                }
                Ok(_) => continue,
                Err(e) => return Err(EdgeError::Transport(format!("mqtt health: {e}"))),
            }
        }
    };
    timeout(Duration::from_millis(timeout_ms.max(3_000)), fut)
        .await
        .map_err(|_| EdgeError::Timeout("mqtt health".into()))?
}
