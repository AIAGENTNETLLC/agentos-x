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
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

/// Path of the edition stamp written by `adapt-agentos-*-base.sh`.
const EDITION_PATH: &str = "/etc/agentx/edition";

/// Path of the runtime version stamp written by `adapt-agentos-*-base.sh`
/// and read by `health_gates/rootfs.rs`.
const VERSION_PATH: &str = "/etc/agentos-version";

/// Path of the hardware-class stamp (optional; defaults to "generic").
const HW_CLASS_PATH: &str = "/etc/agentx/hardware-class";

/// Path of the bootloader version stamp (optional; defaults to "1.0.0").
const BOOTLOADER_VER_PATH: &str = "/etc/agentx/bootloader-version";

/// Path of the data schema version stamp (optional; defaults to 1).
const DATA_SCHEMA_PATH: &str = "/etc/agentx/data-schema";

/// Path of the OTA version counter stamp (optional; defaults to 0).
const OTA_VER_PATH: &str = "/etc/agentx/ota-ver";

/// Load the device profile from local metadata stamps instead of hardcoding.
///
/// Reads (all optional with safe defaults):
/// - `/etc/agentx/edition` → `Edition` (default: Desktop)
/// - `/etc/agentos-version` → active slot version string
/// - `/etc/agentx/hardware-class` → hardware class (default: "generic")
/// - `/etc/agentx/bootloader-version` → bootloader semver (default: "1.0.0")
/// - `/etc/agentx/data-schema` → data schema version (default: 1)
/// - `/etc/agentx/ota-ver` → OTA counter (default: 0)
/// - `std::env::consts::ARCH` → `Arch` (compiled-in)
/// - `/proc/cmdline` `agentos_slot=` → active/inactive slot (default: A/B)
fn load_device_profile() -> DeviceProfile {
    // Edition — the critical field that was previously hardcoded.
    let edition = match std::fs::read_to_string(EDITION_PATH) {
        Ok(s) => match s.trim() {
            "desktop" => Edition::Desktop,
            "server" => Edition::Server,
            other => {
                warn!(
                    "unknown edition value '{}' in {}, defaulting to Desktop",
                    other, EDITION_PATH
                );
                Edition::Desktop
            }
        },
        Err(e) => {
            warn!(
                "cannot read {}: {} — defaulting edition to Desktop",
                EDITION_PATH, e
            );
            Edition::Desktop
        }
    };

    // Architecture — derived from compile-time target.
    let arch = match std::env::consts::ARCH {
        "x86_64" => Arch::Amd64,
        "aarch64" => Arch::Arm64,
        other => {
            warn!(
                "unsupported arch '{}', defaulting to Amd64",
                other
            );
            Arch::Amd64
        }
    };

    // Hardware class — optional, defaults to "generic".
    let hardware_class = read_trimmed(HW_CLASS_PATH).unwrap_or_else(|| "generic".to_string());

    // Bootloader version — optional, defaults to "1.0.0".
    let current_bootloader_version =
        read_trimmed(BOOTLOADER_VER_PATH).unwrap_or_else(|| "1.0.0".to_string());

    // Data schema — optional, defaults to 1.
    let current_data_schema = read_trimmed(DATA_SCHEMA_PATH)
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(1);

    // OTA version counter — optional, defaults to 0.
    let current_ota_ver = read_trimmed(OTA_VER_PATH)
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);

    // Active slot version — from /etc/agentos-version stamp.
    let active_version = read_trimmed(VERSION_PATH).unwrap_or_else(|| "unknown".to_string());

    // Active/inactive slot — from /proc/cmdline agentos_slot=A|B.
    let (active_slot, inactive_slot) = detect_active_slot();

    info!(
        "device profile loaded: edition={:?} arch={:?} hw_class={} bootloader={} data_schema={} ota_ver={} active_slot={} active_version={}",
        edition, arch, hardware_class, current_bootloader_version, current_data_schema, current_ota_ver, active_slot, active_version
    );

    DeviceProfile {
        edition,
        arch,
        hardware_class,
        current_bootloader_version,
        current_data_schema,
        current_ota_ver,
        slot_status: SlotStatus {
            active_slot,
            inactive_slot,
            active_version,
            inactive_version: None,
        },
    }
}

/// Read a file and return its trimmed content, or `None` on any error.
fn read_trimmed(path: &str) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Detect the active A/B slot from `/proc/cmdline` (`agentos_slot=A` or `B`).
/// Defaults to `("rootfs.a", "rootfs.b")` when not present.
fn detect_active_slot() -> (String, String) {
    let default = ("rootfs.a".to_string(), "rootfs.b".to_string());
    let cmdline = match std::fs::read_to_string("/proc/cmdline") {
        Ok(s) => s,
        Err(_) => return default,
    };
    for tok in cmdline.split_whitespace() {
        if let Some(val) = tok.strip_prefix("agentos_slot=") {
            let val = val.trim();
            return match val.to_ascii_uppercase().as_str() {
                "A" => ("rootfs.a".to_string(), "rootfs.b".to_string()),
                "B" => ("rootfs.b".to_string(), "rootfs.a".to_string()),
                _ => default,
            };
        }
    }
    default
}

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

    // Load the device profile from local metadata stamps (/etc/agentx/edition,
    // /etc/agentos-version, etc.) instead of hardcoding. This is critical for
    // edition-aware OTA: a Server device must report Edition::Server so that
    // ChannelManifest::is_compatible() matches Server bundles, not Desktop.
    let device_profile = load_device_profile();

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
