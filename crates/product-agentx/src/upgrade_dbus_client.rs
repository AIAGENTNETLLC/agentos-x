//! D-Bus client for `agentos-updated`.
//!
//! [`UpgradeDbusClient`] connects to the system D-Bus and talks to the
//! `cloud.aiagentnet.UpdateManager` service exposed by `agentos-updated`.
//! It implements the same method surface as
//! [`AgentosUpdateApi`](agentos_update_core::api::AgentosUpdateApi) but over
//! D-Bus, returning deserialized Rust types.
//!
//! Complex return values (`UpdateStatus`, `UpdateInfo`, `HistoryEntry`,
//! `FailureReport`) are transported as JSON strings over D-Bus (see
//! `agentos-updated`'s `dbus_service` module for the serialization strategy).
//! This module handles the deserialization back to typed structs.
//!
//! # Usage
//!
//! ```no_run
//! # use product_agentx::upgrade_dbus_client::UpgradeDbusClient;
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let client = UpgradeDbusClient::connect().await?;
//! let status = client.get_status().await?;
//! println!("current phase: {:?}", status.phase);
//! # Ok(())
//! # }
//! ```

use agentos_update_core::api::{FailureReport, HistoryEntry, UpdateInfo};
use agentos_update_core::error::{UpdateError, UpdateErrorCode};
use agentos_update_core::status::UpdateStatus;

/// D-Bus service name for `agentos-updated`.
const SERVICE_NAME: &str = "cloud.aiagentnet.UpdateManager";

/// D-Bus object path for the update manager.
const OBJECT_PATH: &str = "/cloud/aiagentnet/UpdateManager";

/// D-Bus interface name.
const INTERFACE_NAME: &str = "cloud.aiagentnet.UpdateManager";

/// D-Bus client for the `agentos-updated` daemon.
///
/// Constructed via [`UpgradeDbusClient::connect`] which connects to the system
/// bus. The connection is held inside the client; reuse the client across calls
/// rather than re-connecting per request.
pub struct UpgradeDbusClient {
    connection: zbus::Connection,
}

impl UpgradeDbusClient {
    /// Connect to the system D-Bus and return a client.
    pub async fn connect() -> Result<Self, UpdateError> {
        let connection = zbus::Connection::system().await.map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("failed to connect to system D-Bus: {e}"),
            )
        })?;
        Ok(Self { connection })
    }

    /// Construct a client from an existing connection (useful for tests that
    /// share a session bus).
    pub fn with_connection(connection: zbus::Connection) -> Self {
        Self { connection }
    }

    /// Build a proxy for the UpdateManager interface.
    async fn proxy(&self) -> Result<zbus::Proxy<'_>, UpdateError> {
        zbus::Proxy::new(
            &self.connection,
            SERVICE_NAME,
            OBJECT_PATH,
            INTERFACE_NAME,
        )
        .await
        .map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("D-Bus proxy creation failed: {e}"),
            )
        })
    }

    /// Check the channel for available updates.
    ///
    /// If `channel` is `None`, uses the system's default channel.
    pub async fn check(&self, channel: Option<&str>) -> Result<UpdateInfo, UpdateError> {
        let proxy = self.proxy().await?;
        let ch = channel.unwrap_or("");
        let reply = proxy
            .call_method("Check", &(ch))
            .await
            .map_err(|e| dbus_err(e))?;
        let json_str: String = reply.body().deserialize().map_err(|e| dbus_err(e))?;
        serde_json::from_str(&json_str).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("deserialize UpdateInfo: {e}"),
            )
        })
    }

    /// Download the bundle for the given version (or latest if `None`).
    pub async fn download(&self, version: Option<&str>) -> Result<(), UpdateError> {
        let proxy = self.proxy().await?;
        let ver = version.unwrap_or("");
        proxy
            .call_method("Download", &(ver))
            .await
            .map_err(|e| dbus_err(e))?;
        Ok(())
    }

    /// Install the downloaded bundle into the inactive slot.
    pub async fn install(&self, version: Option<&str>) -> Result<(), UpdateError> {
        let proxy = self.proxy().await?;
        let ver = version.unwrap_or("");
        proxy
            .call_method("Install", &(ver))
            .await
            .map_err(|e| dbus_err(e))?;
        Ok(())
    }

    /// Request a reboot into the new slot.
    pub async fn request_reboot(&self) -> Result<(), UpdateError> {
        let proxy = self.proxy().await?;
        proxy
            .call_method("RequestReboot", &())
            .await
            .map_err(|e| dbus_err(e))?;
        Ok(())
    }

    /// Get the current update status.
    pub async fn get_status(&self) -> Result<UpdateStatus, UpdateError> {
        let proxy = self.proxy().await?;
        let reply = proxy
            .call_method("GetStatus", &())
            .await
            .map_err(|e| dbus_err(e))?;
        let json_str: String = reply.body().deserialize().map_err(|e| dbus_err(e))?;
        serde_json::from_str(&json_str).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("deserialize UpdateStatus: {e}"),
            )
        })
    }

    /// Get recent update history entries (most recent first).
    pub async fn get_history(&self, limit: u32) -> Result<Vec<HistoryEntry>, UpdateError> {
        let proxy = self.proxy().await?;
        let reply = proxy
            .call_method("GetHistory", &(limit))
            .await
            .map_err(|e| dbus_err(e))?;
        let json_str: String = reply.body().deserialize().map_err(|e| dbus_err(e))?;
        serde_json::from_str(&json_str).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("deserialize HistoryEntry vec: {e}"),
            )
        })
    }

    /// Get a detailed failure report for a specific update attempt.
    pub async fn get_failure_report(&self, id: &str) -> Result<FailureReport, UpdateError> {
        let proxy = self.proxy().await?;
        let reply = proxy
            .call_method("GetFailureReport", &(id))
            .await
            .map_err(|e| dbus_err(e))?;
        let json_str: String = reply.body().deserialize().map_err(|e| dbus_err(e))?;
        serde_json::from_str(&json_str).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("deserialize FailureReport: {e}"),
            )
        })
    }

    /// Cancel an in-progress update (only during download phase).
    pub async fn cancel(&self) -> Result<(), UpdateError> {
        let proxy = self.proxy().await?;
        proxy
            .call_method("Cancel", &())
            .await
            .map_err(|e| dbus_err(e))?;
        Ok(())
    }
}

/// Convert a zbus D-Bus error to an [`UpdateError`].
///
/// D-Bus method-call errors arrive as `zbus::Error` wrapping a
/// `zbus::fdo::Error`. The `fdo::Error::Failed` variant carries a message
/// string that the daemon formatted as `[code(u32)] message`. We try to
/// parse the code back out; if parsing fails, we default to `Unknown`.
fn dbus_err(e: zbus::Error) -> UpdateError {
    let msg = format!("{e}");
    // The daemon formats errors as: "[code-name(code)] message"
    // Try to extract the numeric code from the brackets.
    if let Some(start) = msg.find('(') {
        if let Some(end) = msg[start..].find(')') {
            let code_str = &msg[start + 1..start + end];
            if let Ok(code_num) = code_str.parse::<u32>() {
                let code = code_from_u32(code_num);
                let detail = msg.rsplit(')').next().unwrap_or(&msg).trim();
                return UpdateError::new(code, detail);
            }
        }
    }
    UpdateError::new(UpdateErrorCode::Unknown, msg)
}

/// Map a numeric error code back to the enum.
fn code_from_u32(n: u32) -> UpdateErrorCode {
    match n {
        0 => UpdateErrorCode::Ok,
        1 => UpdateErrorCode::Unknown,
        2 => UpdateErrorCode::Cancelled,
        3 => UpdateErrorCode::Timeout,
        100 => UpdateErrorCode::NetworkUnreachable,
        101 => UpdateErrorCode::DownloadInterrupted,
        102 => UpdateErrorCode::DownloadChecksumMismatch,
        200 => UpdateErrorCode::ChannelManifestSignatureInvalid,
        201 => UpdateErrorCode::BundleSignatureInvalid,
        202 => UpdateErrorCode::DowngradeRejected,
        300 => UpdateErrorCode::EditionMismatch,
        301 => UpdateErrorCode::ArchMismatch,
        302 => UpdateErrorCode::HardwareClassMismatch,
        303 => UpdateErrorCode::BootloaderVersionTooLow,
        304 => UpdateErrorCode::DataSchemaRangeMismatch,
        400 => UpdateErrorCode::InsufficientSpace,
        401 => UpdateErrorCode::PowerSupplyUnstable,
        402 => UpdateErrorCode::DiskHealthPoor,
        403 => UpdateErrorCode::SnapshotCapabilityMissing,
        404 => UpdateErrorCode::ServiceNotQuiescable,
        405 => UpdateErrorCode::UnsupportedEtcDrift,
        500 => UpdateErrorCode::InactiveSlotWriteFailed,
        501 => UpdateErrorCode::InactiveSlotVerifyFailed,
        502 => UpdateErrorCode::BootEntryWriteFailed,
        600 => UpdateErrorCode::BootValidationFailed,
        601 => UpdateErrorCode::KernelPanic,
        602 => UpdateErrorCode::InitramfsMountFailed,
        603 => UpdateErrorCode::SystemdUnitTimeout,
        700 => UpdateErrorCode::MigrationFailed,
        701 => UpdateErrorCode::PgCheckpointFailed,
        702 => UpdateErrorCode::SchemaMismatch,
        703 => UpdateErrorCode::SnapshotFailed,
        800 => UpdateErrorCode::HealthGateFailed,
        801 => UpdateErrorCode::AgentxHealthFailed,
        802 => UpdateErrorCode::UiHealthFailed,
        803 => UpdateErrorCode::SecurityGateFailed,
        900 => UpdateErrorCode::RollbackFailed,
        901 => UpdateErrorCode::BothSlotsUnbootable,
        _ => UpdateErrorCode::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_from_u32_round_trip() {
        // Every error code should round-trip through u32.
        for code in [
            UpdateErrorCode::Ok,
            UpdateErrorCode::Unknown,
            UpdateErrorCode::Cancelled,
            UpdateErrorCode::NetworkUnreachable,
            UpdateErrorCode::InsufficientSpace,
            UpdateErrorCode::KernelPanic,
            UpdateErrorCode::HealthGateFailed,
            UpdateErrorCode::BothSlotsUnbootable,
        ] {
            let back = code_from_u32(code.as_u32());
            assert_eq!(code, back, "round-trip failed for {:?}", code);
        }
    }

    #[test]
    fn code_from_u32_unknown_returns_unknown() {
        let code = code_from_u32(99999);
        assert_eq!(code, UpdateErrorCode::Unknown);
    }

    #[test]
    fn dbus_constants_match_daemon() {
        // These must match the constants in agentos-updated's dbus_service.rs.
        assert_eq!(SERVICE_NAME, "cloud.aiagentnet.UpdateManager");
        assert_eq!(OBJECT_PATH, "/cloud/aiagentnet/UpdateManager");
        assert_eq!(INTERFACE_NAME, "cloud.aiagentnet.UpdateManager");
    }

    #[test]
    fn dbus_err_parses_known_code() {
        // Simulate a D-Bus error message from the daemon.
        // The daemon formats: "[insufficient-space(400)] need 2 GiB"
        let zbus_err = zbus::Error::from(zbus::fdo::Error::Failed(
            "[insufficient-space(400)] need 2 GiB".into(),
        ));
        let update_err = dbus_err(zbus_err);
        assert_eq!(update_err.code, UpdateErrorCode::InsufficientSpace);
        assert!(update_err.message.contains("need 2 GiB"));
    }
}
