//! AGPK v1 contract types — schema-aligned with Spec §6–§7.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const AGPK_FORMAT_VERSION: &str = "1.0";
pub const AGPK_TOOL_PREFIX: &str = "agpk";

/// First-class package source channels (Spec D3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgpkSource {
    Preinstall,
    AgentPackage,
}

impl AgpkSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preinstall => "preinstall",
            Self::AgentPackage => "agent_package",
        }
    }
}

/// Stable AGPK error codes (Spec §6.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgpkErrorCode {
    ApprovalRequired,
    ApprovalUnavailable,
    UnsignedAckRequired,
    NotFound,
    Conflict,
    VerifyFailed,
    SourceUnsupported,
    PreinstallImmutable,
    InvalidPackage,
    Io,
    CommandFailed,
}

impl AgpkErrorCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ApprovalRequired => "approval_required",
            Self::ApprovalUnavailable => "approval_unavailable",
            Self::UnsignedAckRequired => "unsigned_ack_required",
            Self::NotFound => "not_found",
            Self::Conflict => "conflict",
            Self::VerifyFailed => "verify_failed",
            Self::SourceUnsupported => "source_unsupported",
            Self::PreinstallImmutable => "preinstall_immutable",
            Self::InvalidPackage => "invalid_package",
            Self::Io => "io",
            Self::CommandFailed => "command_failed",
        }
    }
}

impl std::fmt::Display for AgpkErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AgpkError {
    #[error("{code}: {message}")]
    Coded {
        code: AgpkErrorCode,
        message: String,
    },
}

impl AgpkError {
    pub fn new(code: AgpkErrorCode, message: impl Into<String>) -> Self {
        Self::Coded {
            code,
            message: message.into(),
        }
    }

    pub fn code(&self) -> &AgpkErrorCode {
        match self {
            Self::Coded { code, .. } => code,
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Self::Coded { code, message } => serde_json::json!({
                "error": code.as_str(),
                "message": message,
            }),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgpkVendor {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgpkAhcpMeta {
    #[serde(default)]
    pub signed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    /// Optional signature blob / fingerprint when signed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LifecycleEntry {
    #[serde(default = "default_cli_method")]
    pub method: String,
    #[serde(default)]
    pub entry: Vec<String>,
}

fn default_cli_method() -> String {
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

/// Root `agpk.json` manifest (Spec §7.3).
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
    #[serde(default = "default_source_class")]
    pub source_class: String,
    #[serde(default)]
    pub ahcp: AgpkAhcpMeta,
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

fn default_source_class() -> String {
    "agent_package".to_string()
}

impl Default for AgpkAhcpMeta {
    fn default() -> Self {
        Self {
            signed: false,
            surface: None,
            badge: None,
            signature: None,
        }
    }
}

impl AgpkManifest {
    pub fn source(&self) -> AgpkSource {
        match self.source_class.as_str() {
            "preinstall" => AgpkSource::Preinstall,
            _ => AgpkSource::AgentPackage,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRecord {
    pub channel: String,
    pub confirmed: bool,
    #[serde(default)]
    pub ack_unsigned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgpkReceipt {
    pub receipt_id: String,
    pub op: String,
    pub package_id: String,
    pub version: String,
    pub source: String,
    pub ahcp_signed: bool,
    pub approval: ApprovalRecord,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_path: Option<PathBuf>,
}

/// Installed package record in local AGPK store.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledPackage {
    pub package_id: String,
    pub name: String,
    pub version: String,
    pub source: String,
    pub ahcp_signed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_path: Option<PathBuf>,
    pub installed_at: String,
    #[serde(default)]
    pub replaceable: bool,
    #[serde(default)]
    pub immutable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanItem {
    pub package_id: String,
    pub name: String,
    pub version: String,
    pub source: String,
    pub ahcp_signed: bool,
    pub requires_approval: bool,
    pub requires_unsigned_ack: bool,
    pub security_prompt: Option<String>,
    pub actions: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApprovalInput {
    /// Human confirmed the install/upgrade/remove choice.
    pub confirmed: bool,
    /// Explicit unsigned acknowledgment (checkbox or `y`).
    pub ack_unsigned: bool,
    /// Preferred channel: "session" | "local" | auto.
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub actor: Option<String>,
    /// When true, attempt interactive local prompt if not already confirmed.
    #[serde(default)]
    pub allow_local_prompt: bool,
    /// Pre-supplied session approval token / flag from IM session.
    #[serde(default)]
    pub session_approved: bool,
}
