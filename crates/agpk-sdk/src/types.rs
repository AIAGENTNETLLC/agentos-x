use serde::{Deserialize, Serialize};

pub const AGPK_FORMAT_VERSION: &str = "1.0";

/// Allowed `driver.kind` values (agent-commands.v1 + edge extension).
pub const ALLOWED_DRIVER_KINDS: &[&str] = &[
    "process",
    "script",
    "cli_scripts",
    "package_declared",
    "agentx_chrome_tools",
    "agentx_builtin_family",
    // IoT / edge device bridges (2026-07-28)
    "agentx_edge_transport",
    "edge_device",
];

/// Drivers that require non-empty per-command `entry` argv for invoke.
pub const PROCESS_LIKE_DRIVERS: &[&str] = &[
    "process",
    "script",
    "cli_scripts",
    "package_declared",
    "agentx_edge_transport",
    "edge_device",
];

/// Drivers that require `device_face` (or capability_domain=iot_edge).
pub const EDGE_DRIVERS: &[&str] = &["agentx_edge_transport", "edge_device"];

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

/// Language contract — third-party packages should not force OS LANG.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocaleSpec {
    /// `follow_system` | `package_fixed` | `agent_selectable`
    #[serde(default = "default_locale_mode")]
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supported: Vec<String>,
}

fn default_locale_mode() -> String {
    "follow_system".into()
}

impl Default for LocaleSpec {
    fn default() -> Self {
        Self {
            mode: default_locale_mode(),
            default: None,
            supported: vec![],
        }
    }
}

/// Optional edge/IoT package metadata on agpk.json.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EdgePackageMeta {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transports: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway_required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Dependency entry — string id or object form used by ui packages.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DependEntry {
    Id(String),
    Spec {
        package_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
    },
}

impl DependEntry {
    pub fn package_id(&self) -> &str {
        match self {
            Self::Id(s) => s.as_str(),
            Self::Spec { package_id, .. } => package_id.as_str(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgpkManifest {
    pub agpk_version: String,
    pub id: String,
    pub name: String,
    pub version: String,
    /// `core` | `ui` | `adapter` — default core semantics when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_kind: Option<String>,
    /// `software` | `engine` | `desktop_control` | `iot_edge` | `security` | `packaging`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_domain: Option<String>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends: Vec<DependEntry>,
    #[serde(default)]
    pub conflicts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<LocaleSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<EdgePackageMeta>,
}

fn default_source() -> String {
    "agent_package".to_string()
}

impl AgpkManifest {
    pub fn package_kind_or_core(&self) -> &str {
        self.package_kind.as_deref().unwrap_or("core")
    }

    pub fn is_iot_edge(&self) -> bool {
        self.capability_domain.as_deref() == Some("iot_edge") || self.edge.is_some()
    }
}
