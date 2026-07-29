use crate::error::{EdgeError, Result};
use crate::profiles::DeviceProfile;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// How the edge stack reaches the device plane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TransportMode {
    /// In-process simulated tags (CI / offline only).
    #[default]
    Sim,
    /// Real MQTT broker.
    Mqtt,
    /// Real CoAP endpoint (UDP).
    Coap,
    /// Prefer MQTT, fall back to sim — **lab only**, forbidden in production mode.
    MqttPrefer,
}

/// Deployment posture — production is fail-closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum IndustrialMode {
    #[default]
    Lab,
    Sim,
    Production,
}

impl IndustrialMode {
    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "production" | "prod" | "plant" => Self::Production,
            "sim" | "simulate" => Self::Sim,
            _ => Self::Lab,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lab => "lab",
            Self::Sim => "sim",
            Self::Production => "production",
        }
    }

    pub fn allows_sim_fallback(self) -> bool {
        !matches!(self, Self::Production)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EdgeConfig {
    pub transport: TransportMode,
    #[serde(default)]
    pub industrial_mode: IndustrialMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mqtt_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mqtt_client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mqtt_username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mqtt_password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coap_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coap_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<DeviceProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_group: Option<String>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    /// Reject read if quality bad/stale (production default true).
    #[serde(default)]
    pub reject_bad_quality: bool,
    /// Reject bare scalar payloads on bus (production may set true).
    #[serde(default)]
    pub reject_legacy_scalar: bool,
    /// Require write ack from gateway (production default true).
    #[serde(default)]
    pub require_write_ack: bool,
    #[serde(default = "default_write_ack_timeout_ms")]
    pub write_ack_timeout_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_stale_ms: Option<u64>,
}

fn default_timeout_ms() -> u64 {
    5_000
}
fn default_write_ack_timeout_ms() -> u64 {
    3_000
}

impl Default for EdgeConfig {
    fn default() -> Self {
        Self {
            transport: TransportMode::Sim,
            industrial_mode: IndustrialMode::Lab,
            mqtt_url: None,
            mqtt_client_id: None,
            mqtt_username: None,
            mqtt_password: None,
            coap_host: None,
            coap_port: None,
            profile_path: None,
            profile: None,
            actor_group: None,
            timeout_ms: default_timeout_ms(),
            reject_bad_quality: false,
            reject_legacy_scalar: false,
            require_write_ack: false,
            write_ack_timeout_ms: default_write_ack_timeout_ms(),
            max_stale_ms: Some(30_000),
        }
    }
}

impl EdgeConfig {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let mut cfg = if let Some(p) = path {
            let raw = fs::read_to_string(p)
                .map_err(|e| EdgeError::Config(format!("read {}: {e}", p.display())))?;
            serde_json::from_str(&raw)
                .map_err(|e| EdgeError::Config(format!("parse {}: {e}", p.display())))?
        } else {
            Self::default()
        };
        cfg.apply_env();
        cfg.apply_mode_defaults();
        Ok(cfg)
    }

    pub fn apply_env(&mut self) {
        if let Ok(v) = std::env::var("EDGE_MODE").or_else(|_| std::env::var("EDGE_INDUSTRIAL_MODE"))
        {
            self.industrial_mode = IndustrialMode::parse(&v);
        }
        if let Ok(v) = std::env::var("EDGE_TRANSPORT") {
            self.transport = match v.to_ascii_lowercase().as_str() {
                "mqtt" => TransportMode::Mqtt,
                "coap" => TransportMode::Coap,
                "mqtt_prefer" | "prefer_mqtt" => TransportMode::MqttPrefer,
                "sim" | "simulate" | "mock" => TransportMode::Sim,
                _ => self.transport,
            };
        }
        if let Ok(v) = std::env::var("EDGE_MQTT_URL") {
            self.mqtt_url = Some(v);
            if matches!(self.transport, TransportMode::Sim)
                && !matches!(self.industrial_mode, IndustrialMode::Production)
            {
                self.transport = TransportMode::MqttPrefer;
            }
        }
        if let Ok(v) = std::env::var("EDGE_MQTT_CLIENT_ID") {
            self.mqtt_client_id = Some(v);
        }
        if let Ok(v) = std::env::var("EDGE_MQTT_USERNAME") {
            self.mqtt_username = Some(v);
        }
        if let Ok(v) = std::env::var("EDGE_MQTT_PASSWORD") {
            self.mqtt_password = Some(v);
        }
        if let Ok(v) = std::env::var("EDGE_COAP_HOST") {
            self.coap_host = Some(v);
        }
        if let Ok(v) = std::env::var("EDGE_COAP_PORT") {
            if let Ok(p) = v.parse() {
                self.coap_port = Some(p);
            }
        }
        if let Ok(v) = std::env::var("EDGE_PROFILE") {
            self.profile_path = Some(PathBuf::from(v));
        }
        if let Ok(v) = std::env::var("EDGE_ACTOR_GROUP") {
            self.actor_group = Some(v);
        }
        if let Ok(v) = std::env::var("EDGE_TIMEOUT_MS") {
            if let Ok(ms) = v.parse() {
                self.timeout_ms = ms;
            }
        }
        if let Ok(v) = std::env::var("EDGE_WRITE_ACK_TIMEOUT_MS") {
            if let Ok(ms) = v.parse() {
                self.write_ack_timeout_ms = ms;
            }
        }
        if let Ok(v) = std::env::var("EDGE_REQUIRE_WRITE_ACK") {
            self.require_write_ack = matches!(v.as_str(), "1" | "true" | "yes");
        }
        if let Ok(v) = std::env::var("EDGE_REJECT_BAD_QUALITY") {
            self.reject_bad_quality = matches!(v.as_str(), "1" | "true" | "yes");
        }
        if let Ok(v) = std::env::var("EDGE_REJECT_LEGACY_SCALAR") {
            self.reject_legacy_scalar = matches!(v.as_str(), "1" | "true" | "yes");
        }
        if let Ok(v) = std::env::var("EDGE_MAX_STALE_MS") {
            if let Ok(ms) = v.parse::<u64>() {
                self.max_stale_ms = Some(ms);
            }
        }
    }

    /// Production fail-closed defaults.
    pub fn apply_mode_defaults(&mut self) {
        if matches!(self.industrial_mode, IndustrialMode::Production) {
            self.reject_bad_quality = true;
            self.require_write_ack = true;
            if matches!(self.transport, TransportMode::MqttPrefer | TransportMode::Sim) {
                // force real bus when production + URL set; else leave for health to fail
                if self.mqtt_url.is_some() {
                    self.transport = TransportMode::Mqtt;
                }
            }
        }
        if matches!(self.industrial_mode, IndustrialMode::Sim) {
            self.transport = TransportMode::Sim;
        }
    }

    pub fn resolve_profile(&self) -> Result<DeviceProfile> {
        if let Some(ref p) = self.profile {
            return Ok(p.clone());
        }
        if let Some(ref path) = self.profile_path {
            return DeviceProfile::load(path);
        }
        Ok(DeviceProfile::siemens_s7_1500_demo())
    }

    pub fn stable_client_id(&self, device_id: &str) -> String {
        if let Some(ref id) = self.mqtt_client_id {
            return id.clone();
        }
        let host = hostname_lite();
        format!("agentx-edge-{host}-{device_id}")
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
            .collect()
    }
}

fn hostname_lite() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "host".into())
}
