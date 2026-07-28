use crate::error::{EdgeError, Result};
use crate::profiles::DeviceProfile;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// How the edge stack reaches the device plane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TransportMode {
    /// In-process simulated tags (default for CI / offline demo).
    #[default]
    Sim,
    /// Real MQTT broker.
    Mqtt,
    /// Real CoAP endpoint (UDP).
    Coap,
    /// Prefer MQTT, fall back to sim on connect failure (demo-friendly).
    MqttPrefer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EdgeConfig {
    pub transport: TransportMode,
    #[serde(default)]
    pub mqtt_url: Option<String>,
    #[serde(default)]
    pub mqtt_client_id: Option<String>,
    #[serde(default)]
    pub coap_host: Option<String>,
    #[serde(default)]
    pub coap_port: Option<u16>,
    /// Path to device profile JSON (S7-1500 / humanoid MCU / …).
    #[serde(default)]
    pub profile_path: Option<PathBuf>,
    /// Inline profile when path not set.
    #[serde(default)]
    pub profile: Option<DeviceProfile>,
    /// Actor/group for ACL checks (from invoke args or env).
    #[serde(default)]
    pub actor_group: Option<String>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_timeout_ms() -> u64 {
    5_000
}

impl Default for EdgeConfig {
    fn default() -> Self {
        Self {
            transport: TransportMode::Sim,
            mqtt_url: None,
            mqtt_client_id: None,
            coap_host: None,
            coap_port: None,
            profile_path: None,
            profile: None,
            actor_group: None,
            timeout_ms: default_timeout_ms(),
        }
    }
}

impl EdgeConfig {
    /// Load config from JSON file + env overrides.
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
        Ok(cfg)
    }

    pub fn apply_env(&mut self) {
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
            if matches!(self.transport, TransportMode::Sim) {
                self.transport = TransportMode::MqttPrefer;
            }
        }
        if let Ok(v) = std::env::var("EDGE_MQTT_CLIENT_ID") {
            self.mqtt_client_id = Some(v);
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
    }

    pub fn resolve_profile(&self) -> Result<DeviceProfile> {
        if let Some(ref p) = self.profile {
            return Ok(p.clone());
        }
        if let Some(ref path) = self.profile_path {
            return DeviceProfile::load(path);
        }
        // default official Siemens S7-1500 demo profile
        Ok(DeviceProfile::siemens_s7_1500_demo())
    }
}
