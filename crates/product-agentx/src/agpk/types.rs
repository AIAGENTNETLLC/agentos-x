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
    /// Spec v2.1: options gate expired.
    GateExpired,
    /// Spec v2.1: options fingerprint mismatch (option swap).
    GateFingerprintMismatch,
    /// Spec v2.1: catalog artifact download failed.
    DownloadFailed,
}

impl AgpkErrorCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ApprovalRequired => "approval_required",
            Self::ApprovalUnavailable => "approval_unavailable",
            Self::UnsignedAckRequired => "unsigned_ack_required",
            Self::NotFound => "not_found",
            Self::Conflict => "conflict",
            Self::VerifyFailed => "verify_failed", // digest_mismatch maps here
            Self::SourceUnsupported => "source_unsupported",
            Self::PreinstallImmutable => "preinstall_immutable",
            Self::InvalidPackage => "invalid_package",
            Self::Io => "io",
            Self::CommandFailed => "command_failed",
            Self::GateExpired => "gate_expired",
            Self::GateFingerprintMismatch => "gate_fingerprint_mismatch",
            Self::DownloadFailed => "download_failed", // network
        }
    }

    /// Script-friendly process exit codes (SPEC 装新软件服务面).
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::NotFound => 2,
            Self::DownloadFailed => 3,
            Self::VerifyFailed => 4, // digest_mismatch
            Self::ApprovalRequired | Self::ApprovalUnavailable => 5,
            Self::UnsignedAckRequired => 6,
            Self::Conflict | Self::PreinstallImmutable => 7,
            Self::GateExpired | Self::GateFingerprintMismatch => 8,
            Self::InvalidPackage | Self::SourceUnsupported => 9,
            Self::Io | Self::CommandFailed => 10,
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

    pub fn exit_code(&self) -> i32 {
        self.code().exit_code()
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

/// Root `agpk.json` manifest (Spec §7.3 + 2026-07-28 protocol: kind/locale/edge).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgpkManifest {
    pub agpk_version: String,
    pub id: String,
    pub name: String,
    pub version: String,
    /// `core` | `ui` | `adapter` — omitted ⇒ core semantics.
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
    #[serde(default = "default_source_class")]
    pub source_class: String,
    #[serde(default)]
    pub ahcp: AgpkAhcpMeta,
    #[serde(default)]
    pub lifecycle: LifecycleSpec,
    #[serde(default)]
    pub cli: CliSpec,
    /// String ids or `{package_id, version}` objects (ui packages).
    #[serde(default)]
    pub depends: Vec<serde_json::Value>,
    #[serde(default)]
    pub conflicts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Language contract: prefer `follow_system`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<serde_json::Value>,
    /// IoT/edge package metadata (transports, gateway_required, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<serde_json::Value>,
    /// Documentation pointers: short in-package + optional longform on AGPK-MARKET.
    /// See monorepo `delivery/DECISION_AGPK_文档分层_长文档市场仓_包内指针_2026-07-28.md`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs: Option<serde_json::Value>,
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

    pub fn package_kind_or_core(&self) -> &str {
        self.package_kind.as_deref().unwrap_or("core")
    }

    pub fn is_iot_edge(&self) -> bool {
        self.capability_domain.as_deref() == Some("iot_edge") || self.edge.is_some()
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options_fingerprint: Option<String>,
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
    /// Path to registered agent-commands.json under `$AGENTX_HOME/agpk/commands/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands_path: Option<PathBuf>,
    pub installed_at: String,
    #[serde(default)]
    pub replaceable: bool,
    #[serde(default)]
    pub immutable: bool,
}

/// One invokable command after install (A0 C3–C4).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgpkCommandEntry {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<String>,
    /// Optional argv for `process` / `script` drivers (relative paths resolve under install root).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<Vec<String>>,
    pub package_id: String,
}

/// Package-level command face registration in system registry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandFaceRegistration {
    pub package_id: String,
    pub version: String,
    pub commands_path: PathBuf,
    /// Local short usage guidance (C1) — agent may read or skip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_path: Option<PathBuf>,
    /// From agpk.json `docs` — longform URIs / market paths; agent chooses whether to fetch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs: Option<serde_json::Value>,
    pub command_ids: Vec<String>,
    pub command_count: usize,
    pub registered_at: String,
    pub active: bool,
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
    /// Session options gate id (Spec v2.1).
    #[serde(default)]
    pub gate_id: Option<String>,
    /// Fingerprint of options snapshot at gate create.
    #[serde(default)]
    pub options_fingerprint: Option<String>,
}

// ── Spec v2.1 product contracts ─────────────────────────────────────────────

/// One option shown to the human (Spec §6.1).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgpkOption {
    pub option_id: String,
    pub ordinal: u32,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub package_id: String,
    pub version: String,
    pub source: String,
    pub source_ref: String,
    pub ahcp_signed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahcp_badge: Option<String>,
    #[serde(default)]
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_version: Option<String>,
    #[serde(default)]
    pub replaceable: bool,
    #[serde(default)]
    pub immutable: bool,
    #[serde(default)]
    pub actions_allowed: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_name: Option<String>,
    #[serde(default)]
    pub os: Vec<String>,
    #[serde(default)]
    pub arch: Vec<String>,
    /// share 软件源信任标：unknown | site_account
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_trust: Option<String>,
    /// elevated | standard | high
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk_flag: Option<String>,
    /// 扫描摘要（若有）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan_summary: Option<String>,
    /// web_anonymous | tool_authenticated
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registration_channel: Option<String>,
}

/// Options message / gate payload (Spec §6.2).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgpkOptionsMessage {
    pub schema: String,
    pub gate_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    pub created_at: String,
    pub expires_at: String,
    pub prompt_text: String,
    pub options: Vec<AgpkOption>,
    pub options_fingerprint: String,
    #[serde(default)]
    pub locale: String,
}

/// Human choice (Spec §6.3).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgpkChoice {
    pub schema: String,
    pub gate_id: String,
    /// select | reject | ack_unsigned_and_select
    pub decision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ordinal: Option<u32>,
    #[serde(default)]
    pub ack_unsigned: bool,
    #[serde(default)]
    pub raw_user_text: String,
    pub chosen_at: String,
}

/// Gate runtime state (Spec §7.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateState {
    OptionsPresented,
    AwaitingUnsignedAck,
    Approved,
    Executing,
    Completed,
    Failed,
    Cancelled,
    Expired,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgpkGate {
    pub gate_id: String,
    pub state: GateState,
    pub message: AgpkOptionsMessage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_option_id: Option<String>,
    #[serde(default)]
    pub ack_unsigned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
}

/// Catalog document (Spec §6.7).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgpkCatalog {
    pub schema: String,
    pub catalog_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub packages: Vec<CatalogPackage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogPackage {
    pub package_id: String,
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub ahcp_signed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahcp_badge: Option<String>,
    #[serde(default)]
    pub os: Vec<String>,
    #[serde(default)]
    pub arch: Vec<String>,
    pub artifact: CatalogArtifact,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor: Option<AgpkVendor>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogArtifact {
    /// dir_tarball | local_path | inline_dir
    pub kind: String,
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}
