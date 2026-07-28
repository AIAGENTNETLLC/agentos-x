//! MQTT transport for edge tags (publish/subscribe via rumqttc).

use crate::error::{EdgeError, Result};
use crate::profiles::DeviceProfile;
use rumqttc::{AsyncClient, Event, Incoming, MqttOptions, QoS};
use serde_json::Value;
use std::time::Duration;
use tokio::time::timeout;

pub struct MqttEndpoint {
    pub host: String,
    pub port: u16,
    pub client_id: String,
}

/// Parse `mqtt://host:port` or `host:port` or bare host.
pub fn parse_mqtt_url(url: &str, default_port: u16) -> Result<MqttEndpoint> {
    let s = url.trim();
    let s = s
        .strip_prefix("mqtts://")
        .or_else(|| s.strip_prefix("mqtt://"))
        .or_else(|| s.strip_prefix("tcp://"))
        .unwrap_or(s);
    let (host, port) = if let Some((h, p)) = s.rsplit_once(':') {
        let port: u16 = p
            .parse()
            .map_err(|_| EdgeError::Config(format!("bad mqtt port in {url}")))?;
        (h.to_string(), port)
    } else {
        (s.to_string(), default_port)
    };
    if host.is_empty() {
        return Err(EdgeError::Config("empty mqtt host".into()));
    }
    Ok(MqttEndpoint {
        host,
        port,
        client_id: format!("agentx-edge-{}", &uuid::Uuid::new_v4().to_string()[..8]),
    })
}

async fn connect(
    url: &str,
    client_id: Option<&str>,
    keep_alive: Duration,
) -> Result<(AsyncClient, rumqttc::EventLoop)> {
    let mut ep = parse_mqtt_url(url, 1883)?;
    if let Some(id) = client_id {
        ep.client_id = id.to_string();
    }
    let mut opts = MqttOptions::new(&ep.client_id, &ep.host, ep.port);
    opts.set_keep_alive(keep_alive);
    opts.set_clean_session(true);
    let (client, eventloop) = AsyncClient::new(opts, 32);
    Ok((client, eventloop))
}

/// Publish a JSON value to the tag topic; waits briefly for ConnAck path.
pub async fn mqtt_publish_tag(
    url: &str,
    client_id: Option<&str>,
    profile: &DeviceProfile,
    tag_id: &str,
    value: &Value,
    timeout_ms: u64,
) -> Result<()> {
    let topic = profile.mqtt_tag_topic(tag_id);
    let payload = serde_json::to_vec(value)
        .map_err(|e| EdgeError::Transport(e.to_string()))?;
    let qos = match profile.mqtt.qos {
        0 => QoS::AtMostOnce,
        2 => QoS::ExactlyOnce,
        _ => QoS::AtLeastOnce,
    };
    let (client, mut eventloop) = connect(url, client_id, Duration::from_secs(5)).await?;
    let fut = async {
        // drive eventloop until connected then publish
        loop {
            match eventloop.poll().await {
                Ok(Event::Incoming(Incoming::ConnAck(_))) => {
                    client
                        .publish(&topic, qos, false, payload.clone())
                        .await
                        .map_err(|e| EdgeError::Transport(format!("publish: {e}")))?;
                    // allow flush
                    for _ in 0..5 {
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

/// Subscribe to tag topic and wait for one message (or timeout).
pub async fn mqtt_read_tag(
    url: &str,
    client_id: Option<&str>,
    profile: &DeviceProfile,
    tag_id: &str,
    timeout_ms: u64,
) -> Result<Value> {
    let topic = profile.mqtt_tag_topic(tag_id);
    let (client, mut eventloop) = connect(url, client_id, Duration::from_secs(5)).await?;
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
                        let v: Value = serde_json::from_slice(&p.payload).unwrap_or_else(|_| {
                            Value::String(String::from_utf8_lossy(&p.payload).into_owned())
                        });
                        return Ok(v);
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
                "mqtt read {tag_id} — no retained/published message on {topic}"
            ))
        })?
}

/// List: publish presence and return configured topics (broker may not enumerate).
pub async fn mqtt_probe(
    url: &str,
    client_id: Option<&str>,
    profile: &DeviceProfile,
    timeout_ms: u64,
) -> Result<serde_json::Value> {
    let status = profile.mqtt_status_topic();
    let payload = serde_json::json!({
        "ok": true,
        "device_id": profile.device_id,
        "profile": profile.profile,
        "ts": chrono::Utc::now().to_rfc3339(),
    });
    let body = serde_json::to_vec(&payload).unwrap();
    let (client, mut eventloop) = connect(url, client_id, Duration::from_secs(5)).await?;
    let fut = async {
        loop {
            match eventloop.poll().await {
                Ok(Event::Incoming(Incoming::ConnAck(_))) => {
                    client
                        .publish(&status, QoS::AtLeastOnce, true, body.clone())
                        .await
                        .map_err(|e| EdgeError::Transport(format!("status publish: {e}")))?;
                    for _ in 0..3 {
                        let _ = eventloop.poll().await;
                    }
                    return Ok(serde_json::json!({
                        "broker_ok": true,
                        "status_topic": status,
                        "tag_topics": profile.tags.iter().map(|t| profile.mqtt_tag_topic(&t.id)).collect::<Vec<_>>(),
                    }));
                }
                Ok(_) => continue,
                Err(e) => return Err(EdgeError::Transport(format!("mqtt probe: {e}"))),
            }
        }
    };
    timeout(Duration::from_millis(timeout_ms), fut)
        .await
        .map_err(|_| EdgeError::Timeout("mqtt probe".into()))?
}
