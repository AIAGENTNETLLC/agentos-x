//! `agentos-updated` — the OTA update control-plane daemon.
//!
//! This binary owns the [`UpdateOrchestrator`] and exposes it over the system
//! D-Bus as `cloud.aiagentnet.UpdateManager` at `/cloud/aiagentnet/UpdateManager`.
//!
//! The daemon is `Type=dbus` in systemd: it signals readiness by acquiring the
//! well-known D-Bus name. It runs until SIGINT/SIGTERM is received.
//!
//! # Filesystem layout
//!
//! - State file: `/var/lib/agentos-update/state.json`
//! - Download dir: `/var/cache/agentos-update/downloads/`
//! - Data dir: `/var/lib/agentos-update/data/`
//!
//! # D-Bus interface
//!
//! See [`dbus_service::UpdateManagerDBus`] for the complete method list.

mod dbus_service;

use std::path::PathBuf;
use std::sync::Arc;

use agentos_update_core::compatibility::{DeviceProfile, SlotStatus};
use agentos_update_core::schema::composition::{Arch, Edition};
use agentos_update_core::service::orchestrator::UpdateOrchestrator;

use tokio::sync::Mutex;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

/// Default state file path.
const DEFAULT_STATE_PATH: &str = "/var/lib/agentos-update/state.json";

/// Default download directory.
const DEFAULT_DOWNLOAD_DIR: &str = "/var/cache/agentos-update/downloads";

/// Default data directory.
const DEFAULT_DATA_DIR: &str = "/var/lib/agentos-update/data";

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .init();

    info!("agentos-updated starting");

    let state_path = PathBuf::from(DEFAULT_STATE_PATH);
    let download_dir = PathBuf::from(DEFAULT_DOWNLOAD_DIR);
    let data_dir = PathBuf::from(DEFAULT_DATA_DIR);

    // Ensure parent directories exist.
    if let Some(parent) = state_path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    std::fs::create_dir_all(&download_dir).ok();
    std::fs::create_dir_all(&data_dir).ok();

    // Build a default device profile. In production this would be read from
    // the device's hardware identity (EFI vars / Device Tree / /etc/agentx/).
    // For now we use conservative defaults that allow the daemon to start
    // even when no explicit profile is configured.
    let device_profile = DeviceProfile {
        edition: Edition::Desktop,
        arch: Arch::Amd64,
        hardware_class: "generic".to_string(),
        current_bootloader_version: "1.0.0".to_string(),
        current_data_schema: 1,
        current_ota_ver: 0,
        slot_status: SlotStatus {
            active_slot: "rootfs.a".to_string(),
            inactive_slot: "rootfs.b".to_string(),
            active_version: "unknown".to_string(),
            inactive_version: None,
        },
    };

    let orchestrator = UpdateOrchestrator::new(
        device_profile,
        state_path.clone(),
        download_dir,
        data_dir,
    );

    // Load or reconstruct state from disk.
    let orchestrator = Arc::new(Mutex::new(orchestrator));
    {
        let orch = orchestrator.lock().await;
        match orch.load_or_reconstruct_state().await {
            Ok(()) => info!("state loaded or reconstructed successfully"),
            Err(e) => error!("failed to load state, continuing with default: {e}"),
        }
    }

    // Build and register the D-Bus service.
    let dbus_service = dbus_service::UpdateManagerDBus::new(orchestrator.clone());

    let connection = zbus::Connection::system().await.map_err(|e| {
        error!("failed to connect to system D-Bus: {e}");
        e
    })?;

    connection
        .object_server()
        .at(dbus_service::DBUS_OBJECT_PATH, dbus_service)
        .await?;

    connection
        .request_name(dbus_service::DBUS_SERVICE_NAME)
        .await?;

    info!(
        "D-Bus name {} acquired at {} — daemon ready",
        dbus_service::DBUS_SERVICE_NAME,
        dbus_service::DBUS_OBJECT_PATH
    );

    // Wait for shutdown signal.
    let ctrl_c = tokio::signal::ctrl_c();
    let mut sigterm =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;

    tokio::select! {
        _ = ctrl_c => info!("received SIGINT, shutting down"),
        _ = sigterm.recv() => info!("received SIGTERM, shutting down"),
    }

    info!("agentos-updated stopped");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_paths_are_absolute() {
        assert!(DEFAULT_STATE_PATH.starts_with('/'));
        assert!(DEFAULT_DOWNLOAD_DIR.starts_with('/'));
        assert!(DEFAULT_DATA_DIR.starts_with('/'));
    }

    #[test]
    fn dbus_constants_are_consistent() {
        // The service name and interface name should match the zbus macro.
        assert_eq!(
            dbus_service::DBUS_SERVICE_NAME,
            "cloud.aiagentnet.UpdateManager"
        );
        assert_eq!(
            dbus_service::DBUS_INTERFACE_NAME,
            dbus_service::DBUS_SERVICE_NAME
        );
        // Object path should be a valid D-Bus path starting with '/'.
        assert!(dbus_service::DBUS_OBJECT_PATH.starts_with('/'));
    }
}
