use serde::{Deserialize, Serialize};

pub const AGPK_FORMAT_VERSION: &str = "1.0";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgpkVendor {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AhcpMeta {
    #[serde(default)]
    pub signed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LifecycleEntry {
    #[serde(default = "default_cli")]
    pub method: String,
    #[serde(default)]
    pub entry: Vec<String>,
}

fn default_cli() -> String {
    "cli".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LifecycleSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<LifecycleEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uninstall: Option<LifecycleEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade: Option<LifecycleEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<LifecycleEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CliSpec {
    #[serde(default)]
    pub apt_style: bool,
    #[serde(default)]
    pub provides: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgpkManifest {
    pub agpk_version: String,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub os: Vec<String>,
    #[serde(default)]
    pub arch: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor: Option<AgpkVendor>,
    #[serde(default = "default_source")]
    pub source_class: String,
    #[serde(default)]
    pub ahcp: AhcpMeta,
    #[serde(default)]
    pub lifecycle: LifecycleSpec,
    #[serde(default)]
    pub cli: CliSpec,
    #[serde(default)]
    pub depends: Vec<String>,
    #[serde(default)]
    pub conflicts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

fn default_source() -> String {
    "agent_package".to_string()
}
