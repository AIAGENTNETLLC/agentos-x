//! Async API trait for the update service.
//!
//! [`AgentosUpdateApi`] is the contract between the update daemon
//! (`agentos-updated`) and its clients (UI, CLI, D-Bus). All methods are
//! async and return `Result<T, `[`UpdateError`]`>`.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::{UpdateError, UpdateErrorCode};
use crate::schema::composition::{Arch, Edition};
use crate::schema::slot::SlotName;
use crate::state::UpdateState;
use crate::status::UpdateStatus;

/// Information about an available update (returned by
/// [`AgentosUpdateApi::check`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    /// Version string of the available update.
    pub version: String,
    /// Optional release notes (markdown or plain text).
    pub release_notes: Option<String>,
    /// Bundle size in bytes.
    pub size_bytes: u64,
    /// `sha256:...` — bundle digest.
    pub digest: String,
    /// Edition the bundle targets.
    pub edition: Edition,
    /// Architecture the bundle targets.
    pub arch: Arch,
    /// Hardware class the bundle targets.
    pub hardware_class: String,
    /// Source data schema version (what the running system must have).
    pub data_schema_from: u32,
    /// Target data schema version (what the bundle will migrate to).
    pub data_schema_to: u32,
    /// Whether the update can be safely rolled back.
    pub rollback_safe: bool,
    /// Channel the update was found on.
    pub channel: String,
}

/// A single entry in the update history log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Unique identifier for this update attempt.
    pub id: String,
    /// Version that was being updated to.
    pub version: String,
    /// Version that was running before the update.
    pub previous_version: Option<String>,
    /// Final phase the update reached.
    pub phase: UpdateState,
    /// RFC 3339 timestamp when the update started.
    pub started_at: String,
    /// RFC 3339 timestamp when the update finished (committed / failed / rolled back).
    pub finished_at: Option<String>,
    /// Whether the update was committed successfully.
    pub success: bool,
    /// Error code if the update failed.
    pub error_code: Option<UpdateErrorCode>,
    /// Human-readable error message if the update failed.
    pub error_message: Option<String>,
}

/// Detailed failure report for a specific update attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureReport {
    /// Unique identifier matching the [`HistoryEntry::id`].
    pub id: String,
    /// Version that was being updated to.
    pub version: String,
    /// Phase in which the failure occurred.
    pub phase: UpdateState,
    /// Error code.
    pub error_code: UpdateErrorCode,
    /// Human-readable error message.
    pub error_message: String,
    /// RFC 3339 timestamp of the failure.
    pub timestamp: String,
    /// Slot involved in the failure (if applicable).
    pub slot: Option<SlotName>,
    /// Whether a rollback was triggered as a result of this failure.
    pub rollback_triggered: bool,
    /// Optional extended details (stack trace, logs, etc.).
    pub details: Option<String>,
}

/// Async API trait for the AgentOS update service.
///
/// Implemented by the update daemon (`agentos-updated`) and consumed by:
/// - The desktop UI (via D-Bus).
/// - The CLI (`agentos-update` command).
/// - Remote management (via the agentx API).
#[async_trait]
pub trait AgentosUpdateApi: Send + Sync {
    /// Check the channel for available updates.
    ///
    /// If `channel` is `None`, uses the system's configured default channel.
    async fn check(&self, channel: Option<&str>) -> Result<UpdateInfo, UpdateError>;

    /// Download the bundle for the given version (or latest if `None`).
    async fn download(&self, version: Option<&str>) -> Result<(), UpdateError>;

    /// Install the downloaded bundle: write to the inactive slot, verify, and
    /// prepare for reboot. Does not reboot — call [`request_reboot`](Self::request_reboot)
    /// after user confirmation.
    async fn install(&self, version: Option<&str>) -> Result<(), UpdateError>;

    /// Request a reboot into the new slot.
    ///
    /// Only valid after [`install`](Self::install) has reached
    /// [`ReadyToReboot`](UpdateState::ReadyToReboot).
    async fn request_reboot(&self) -> Result<(), UpdateError>;

    /// Get the current update status.
    async fn get_status(&self) -> Result<UpdateStatus, UpdateError>;

    /// Get recent update history entries (most recent first).
    async fn get_history(&self, limit: u32) -> Result<Vec<HistoryEntry>, UpdateError>;

    /// Get a detailed failure report for a specific update attempt.
    async fn get_failure_report(&self, id: &str) -> Result<FailureReport, UpdateError>;

    /// Cancel an in-progress update.
    ///
    /// **Only allowed during the download phase.** Cancelling during install
    /// or post-reboot phases is not supported and will return an error.
    async fn cancel(&self) -> Result<(), UpdateError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_info_serde() {
        let info = UpdateInfo {
            version: "1.2.0".into(),
            release_notes: Some("Bug fixes".into()),
            size_bytes: 500_000_000,
            digest: "sha256:abc".into(),
            edition: Edition::Desktop,
            arch: Arch::Amd64,
            hardware_class: "generic".into(),
            data_schema_from: 2,
            data_schema_to: 3,
            rollback_safe: true,
            channel: "stable".into(),
        };
        let json = serde_json::to_string(&info).unwrap();
        let back: UpdateInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(back.version, "1.2.0");
        assert_eq!(back.edition, Edition::Desktop);
        assert!(back.rollback_safe);
    }

    #[test]
    fn history_entry_serde() {
        let entry = HistoryEntry {
            id: "upd-001".into(),
            version: "1.1.0".into(),
            previous_version: Some("1.0.0".into()),
            phase: UpdateState::Committed,
            started_at: "2026-07-22T01:00:00Z".into(),
            finished_at: Some("2026-07-22T01:05:00Z".into()),
            success: true,
            error_code: None,
            error_message: None,
        };
        let json = serde_json::to_string(&entry).unwrap();
        let back: HistoryEntry = serde_json::from_str(&json).unwrap();
        assert!(back.success);
        assert_eq!(back.phase, UpdateState::Committed);
    }

    #[test]
    fn failure_report_serde() {
        let report = FailureReport {
            id: "upd-002".into(),
            version: "1.2.0".into(),
            phase: UpdateState::BootValidating,
            error_code: UpdateErrorCode::KernelPanic,
            error_message: "kernel panic: not syncing".into(),
            timestamp: "2026-07-22T02:00:00Z".into(),
            slot: Some(SlotName::RootfsB),
            rollback_triggered: true,
            details: Some("dmesg excerpt...".into()),
        };
        let json = serde_json::to_string(&report).unwrap();
        let back: FailureReport = serde_json::from_str(&json).unwrap();
        assert_eq!(back.error_code, UpdateErrorCode::KernelPanic);
        assert!(back.rollback_triggered);
        assert_eq!(back.slot, Some(SlotName::RootfsB));
    }

    #[test]
    fn failure_report_no_slot() {
        let report = FailureReport {
            id: "upd-003".into(),
            version: "1.2.0".into(),
            phase: UpdateState::Verifying,
            error_code: UpdateErrorCode::BundleSignatureInvalid,
            error_message: "CMS signature verification failed".into(),
            timestamp: "2026-07-22T03:00:00Z".into(),
            slot: None,
            rollback_triggered: false,
            details: None,
        };
        let json = serde_json::to_string(&report).unwrap();
        assert!(json.contains(r#""slot":null"#));
        let back: FailureReport = serde_json::from_str(&json).unwrap();
        assert!(back.slot.is_none());
        assert!(!back.rollback_triggered);
    }
}
