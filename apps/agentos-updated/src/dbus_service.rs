//! D-Bus interface for `agentos-updated`.
//!
//! [`UpdateManagerDBus`] is the zbus interface struct registered on the system
//! bus at `cloud.aiagentnet.UpdateManager` / `/cloud/aiagentnet/UpdateManager`.
//!
//! Each method delegates to the inner [`UpdateOrchestrator`] (held behind a
//! `Mutex`). Complex return values are serialized to JSON strings because the
//! core types (`UpdateStatus`, `UpdateInfo`, `HistoryEntry`, `FailureReport`)
//! derive `serde::{Serialize, Deserialize}` but not `zbus::zvariant::Type`;
//! the CLI client deserializes them back on the caller side.
//!
//! Errors are converted from [`UpdateError`] to [`zbus::fdo::Error`] with the
//! error code preserved in the error message so the client can recover it.

use std::sync::Arc;

use agentos_update_core::api::AgentosUpdateApi;
use agentos_update_core::error::{UpdateError, UpdateErrorCode};
use agentos_update_core::service::orchestrator::UpdateOrchestrator;

use tokio::sync::Mutex;
use zbus::fdo;

/// Well-known D-Bus service name for the update daemon.
pub const DBUS_SERVICE_NAME: &str = "cloud.aiagentnet.UpdateManager";

/// D-Bus object path for the update manager.
pub const DBUS_OBJECT_PATH: &str = "/cloud/aiagentnet/UpdateManager";

/// D-Bus interface name.
pub const DBUS_INTERFACE_NAME: &str = "cloud.aiagentnet.UpdateManager";

/// zbus interface struct wrapping the update orchestrator.
///
/// Held behind `Arc<Mutex<UpdateOrchestrator>>` so that concurrent D-Bus
/// method calls are serialized at the orchestrator level (state mutations
/// must not interleave).
pub struct UpdateManagerDBus {
    orchestrator: Arc<Mutex<UpdateOrchestrator>>,
}

impl UpdateManagerDBus {
    /// Construct the D-Bus interface from an orchestrator handle.
    pub fn new(orchestrator: Arc<Mutex<UpdateOrchestrator>>) -> Self {
        Self { orchestrator }
    }
}

/// Convert an [`UpdateError`] to a [`fdo::Error`] preserving the code.
fn err_to_dbus(e: UpdateError) -> fdo::Error {
    fdo::Error::Failed(format!("[{}({})] {}", e.code, e.code.as_u32(), e.message))
}

/// Serialize a value to a JSON string, mapping serde errors to `fdo::Error`.
fn to_json<T: serde::Serialize>(value: &T) -> fdo::Result<String> {
    serde_json::to_string(value).map_err(|e| fdo::Error::Failed(format!("serialization: {e}")))
}

#[zbus::interface(name = "cloud.aiagentnet.UpdateManager")]
impl UpdateManagerDBus {
    /// Check the channel for available updates.
    ///
    /// Returns a JSON-serialized [`UpdateInfo`]. If `channel` is empty,
    /// the system's default channel is used.
    async fn check(&self, channel: &str) -> fdo::Result<String> {
        let ch = if channel.is_empty() { None } else { Some(channel) };
        let orch = self.orchestrator.lock().await;
        let info = orch.check(ch).await.map_err(err_to_dbus)?;
        to_json(&info)
    }

    /// Download the bundle for the given version (or latest if empty).
    async fn download(&self, version: &str) -> fdo::Result<()> {
        let orch = self.orchestrator.lock().await;
        let ver = if version.is_empty() { None } else { Some(version) };
        orch.download(ver).await.map_err(err_to_dbus)
    }

    /// Install the downloaded bundle into the inactive slot.
    ///
    /// After this succeeds, the system is ready to reboot into the new slot.
    async fn install(&self, version: &str) -> fdo::Result<()> {
        let orch = self.orchestrator.lock().await;
        let ver = if version.is_empty() { None } else { Some(version) };
        orch.install(ver).await.map_err(err_to_dbus)
    }

    /// Request a reboot into the new slot.
    ///
    /// Only valid after `install` has reached the `ReadyToReboot` phase.
    async fn request_reboot(&self) -> fdo::Result<()> {
        let orch = self.orchestrator.lock().await;
        orch.request_reboot().await.map_err(err_to_dbus)
    }

    /// Get the current update status as a JSON-serialized [`UpdateStatus`].
    async fn get_status(&self) -> fdo::Result<String> {
        let orch = self.orchestrator.lock().await;
        let status = orch.get_status().await.map_err(err_to_dbus)?;
        to_json(&status)
    }

    /// Get recent update history entries (JSON array of [`HistoryEntry`]).
    ///
    /// `limit` caps the number of entries returned (most recent first).
    async fn get_history(&self, limit: u32) -> fdo::Result<String> {
        let orch = self.orchestrator.lock().await;
        let entries = orch.get_history(limit).await.map_err(err_to_dbus)?;
        to_json(&entries)
    }

    /// Get a detailed failure report for a specific update attempt.
    ///
    /// Returns a JSON-serialized [`FailureReport`].
    async fn get_failure_report(&self, id: &str) -> fdo::Result<String> {
        let orch = self.orchestrator.lock().await;
        let report = orch.get_failure_report(id).await.map_err(err_to_dbus)?;
        to_json(&report)
    }

    /// Cancel an in-progress update.
    ///
    /// Only allowed during the download phase.
    async fn cancel(&self) -> fdo::Result<()> {
        let orch = self.orchestrator.lock().await;
        orch.cancel().await.map_err(err_to_dbus)
    }

    /// Get the numeric error code for a given error name.
    ///
    /// This is a convenience method for clients that want to map error
    /// codes to exit codes without parsing the error message string.
    fn error_code_exit(&self, code_name: &str) -> i32 {
        // Parse the kebab-case name back to the enum.
        let code = match code_name {
            "ok" => UpdateErrorCode::Ok,
            "unknown" => UpdateErrorCode::Unknown,
            "cancelled" => UpdateErrorCode::Cancelled,
            "timeout" => UpdateErrorCode::Timeout,
            "network-unreachable" => UpdateErrorCode::NetworkUnreachable,
            "download-interrupted" => UpdateErrorCode::DownloadInterrupted,
            "download-checksum-mismatch" => UpdateErrorCode::DownloadChecksumMismatch,
            "channel-manifest-signature-invalid" => {
                UpdateErrorCode::ChannelManifestSignatureInvalid
            }
            "bundle-signature-invalid" => UpdateErrorCode::BundleSignatureInvalid,
            "downgrade-rejected" => UpdateErrorCode::DowngradeRejected,
            "edition-mismatch" => UpdateErrorCode::EditionMismatch,
            "arch-mismatch" => UpdateErrorCode::ArchMismatch,
            "hardware-class-mismatch" => UpdateErrorCode::HardwareClassMismatch,
            "bootloader-version-too-low" => UpdateErrorCode::BootloaderVersionTooLow,
            "data-schema-range-mismatch" => UpdateErrorCode::DataSchemaRangeMismatch,
            "insufficient-space" => UpdateErrorCode::InsufficientSpace,
            "power-supply-unstable" => UpdateErrorCode::PowerSupplyUnstable,
            "disk-health-poor" => UpdateErrorCode::DiskHealthPoor,
            "snapshot-capability-missing" => UpdateErrorCode::SnapshotCapabilityMissing,
            "service-not-quiescable" => UpdateErrorCode::ServiceNotQuiescable,
            "unsupported-etc-drift" => UpdateErrorCode::UnsupportedEtcDrift,
            "inactive-slot-write-failed" => UpdateErrorCode::InactiveSlotWriteFailed,
            "inactive-slot-verify-failed" => UpdateErrorCode::InactiveSlotVerifyFailed,
            "boot-entry-write-failed" => UpdateErrorCode::BootEntryWriteFailed,
            "boot-validation-failed" => UpdateErrorCode::BootValidationFailed,
            "kernel-panic" => UpdateErrorCode::KernelPanic,
            "initramfs-mount-failed" => UpdateErrorCode::InitramfsMountFailed,
            "systemd-unit-timeout" => UpdateErrorCode::SystemdUnitTimeout,
            "migration-failed" => UpdateErrorCode::MigrationFailed,
            "pg-checkpoint-failed" => UpdateErrorCode::PgCheckpointFailed,
            "schema-mismatch" => UpdateErrorCode::SchemaMismatch,
            "snapshot-failed" => UpdateErrorCode::SnapshotFailed,
            "health-gate-failed" => UpdateErrorCode::HealthGateFailed,
            "agentx-health-failed" => UpdateErrorCode::AgentxHealthFailed,
            "ui-health-failed" => UpdateErrorCode::UiHealthFailed,
            "security-gate-failed" => UpdateErrorCode::SecurityGateFailed,
            "rollback-failed" => UpdateErrorCode::RollbackFailed,
            "both-slots-unbootable" => UpdateErrorCode::BothSlotsUnbootable,
            _ => UpdateErrorCode::Unknown,
        };
        code.exit_code()
    }
}
