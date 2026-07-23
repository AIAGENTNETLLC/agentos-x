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

/// Extract a `KEY="VALUE"` field from a blkid line.
fn extract_field(line: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=\"");
    let start = line.find(&needle)?;
    let val_start = start + needle.len();
    let rest = &line[val_start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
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

    /// Prepare the system for reinstall from a data-disk ISO, then arm GRUB to
    /// boot the ISO on next reboot (`grub-reboot agentos-reinstall`).
    ///
    /// This does NOT reboot — the caller (cc-agentos-panel) asks the user to
    /// click "立即重启" afterwards, or invokes `request_reboot`.
    ///
    /// Steps (all fail-closed):
    ///   1. Scan non-system block devices for an ext4 partition containing
    ///      `/iso-bake/out/agentos-x-desktop*.iso`.
    ///   2. Generate `/etc/grub.d/40_custom` with a `--id agentos-reinstall`
    ///      menuentry that loopbacks the ISO and sources `/boot/grub/loopback.cfg`.
    ///   3. `update-grub` to regenerate `/boot/grub/grub.cfg`.
    ///   4. `grub-reboot agentos-reinstall` (one-shot, does not change default).
    ///
    /// Returns a JSON: `{"iso_path": "/srv/agentnet-data/iso-bake/out/...iso",
    ///                  "data_uuid": "...", "data_device": "/dev/sda1"}`.
    async fn prepare_reinstall(&self) -> fdo::Result<String> {
        use std::process::Command;

        fn fail(msg: impl Into<String>) -> fdo::Error {
            fdo::Error::Failed(msg.into())
        }

        // 1. Scan blkid for ext4 partitions
        let blkid_out = Command::new("blkid")
            .output()
            .map_err(|e| fail(format!("blkid spawn: {e}")))?;
        if !blkid_out.status.success() {
            return Err(fail(format!(
                "blkid failed: {}",
                String::from_utf8_lossy(&blkid_out.stderr)
            )));
        }
        let blkid_text = String::from_utf8_lossy(&blkid_out.stdout);

        // Resolve the system root device to skip it (e.g. /dev/nvme0n1p3 → /dev/nvme0n1)
        let root_dev = std::fs::read_to_string("/proc/mounts")
            .ok()
            .and_then(|m| {
                m.lines().find(|l| l.split_whitespace().nth(1) == Some("/")).and_then(|l| {
                    l.split_whitespace().next().map(|s| s.to_string())
                })
            })
            .unwrap_or_default();
        // Derive whole-disk name: partition /dev/nvme0n1p3 → /dev/nvme0n1 ; /dev/sda3 → /dev/sda
        let root_disk = if let Some(p) = root_dev.strip_prefix("/dev/") {
            if let Some(num_start) = p.find(|c: char| c.is_ascii_digit()) {
                // NVMe: nvme0n1p3 → nvme0n1 (strip pN)
                if p.contains("p") {
                    format!("/dev/{}", &p[..p.rfind('p').unwrap_or(num_start)])
                } else {
                    // SATA: sda3 → sda
                    format!("/dev/{}", &p[..num_start])
                }
            } else {
                format!("/dev/{p}")
            }
        } else {
            String::new()
        };

        let mut found_iso: Option<(String, String, String)> = None; // (iso_path, data_uuid, data_dev)
        for line in blkid_text.lines() {
            // /dev/sda1: UUID="..." LABEL="..." TYPE="ext4"
            let dev = match line.split(':').next() {
                Some(d) => d.trim(),
                None => continue,
            };
            if !dev.starts_with("/dev/") {
                continue;
            }
            // Skip the system disk
            if !root_disk.is_empty()
                && (dev.starts_with(&root_disk)
                    || dev.starts_with(&format!("{root_disk}p"))
                    || dev == &root_disk)
            {
                continue;
            }
            // Only ext4 data partitions
            if !line.contains("TYPE=\"ext4\"") {
                continue;
            }
            let uuid = extract_field(line, "UUID");
            let uuid = match uuid {
                Some(u) => u,
                None => continue,
            };
            // Mount and look for ISO
            let tmp = tempfile::TempDir::new()
                .map_err(|e| fail(format!("tempdir: {e}")))?;
            let mount_status = Command::new("mount")
                .args(["-U", &uuid, tmp.path().to_str().unwrap()])
                .status()
                .map_err(|e| fail(format!("mount spawn: {e}")))?;
            if !mount_status.success() {
                continue;
            }
            // Glob for the newest ISO
            let iso_dir = tmp.path().join("iso-bake/out");
            let mut newest: Option<(std::path::PathBuf, std::time::SystemTime)> = None;
            if let Ok(rd) = std::fs::read_dir(&iso_dir) {
                for ent in rd.flatten() {
                    let name = ent.file_name();
                    let name_s = name.to_string_lossy();
                    if name_s.starts_with("agentos-x-desktop") && name_s.ends_with(".iso") {
                        if let Ok(meta) = ent.metadata() {
                            let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                            if newest.as_ref().map_or(true, |(_, t)| mtime > *t) {
                                newest = Some((ent.path(), mtime));
                            }
                        }
                    }
                }
            }
            if let Some((iso_full, _)) = newest {
                let iso_rel = iso_full
                    .strip_prefix(tmp.path())
                    .unwrap_or(&iso_full)
                    .to_string_lossy()
                    .to_string();
                let _ = Command::new("umount").arg(tmp.path()).status();
                found_iso = Some((iso_rel, uuid.clone(), dev.to_string()));
                break;
            }
            let _ = Command::new("umount").arg(tmp.path()).status();
        }

        let (iso_rel, data_uuid, data_dev) =
            found_iso.ok_or_else(|| fail("no data-disk ISO found (expected /iso-bake/out/agentos-x-desktop*.iso on an ext4 partition)"))?;

        // 2. Generate /etc/grub.d/40_custom
        let custom = "#!/bin/sh\nexec tail -n +3 \"$0\"\n\
            # AgentOS X Desktop — loopback ISO reinstall entry (generated by agentos-updated)\n\
            # Triggered by cc-agentos-panel「重装系统」via D-Bus prepare_reinstall.\n";
        let menuentry = format!(
            "menuentry \"AgentOS Reinstall (from data disk)\" --id agentos-reinstall {{\n\
            \x20   insmod part_gpt\n\
            \x20   insmod part_msdos\n\
            \x20   insmod ext2\n\
            \x20   search --no-floppy --fs-uuid --set=root {uuid}\n\
            \x20   set iso_path=/{iso}\n\
            \x20   export iso_path\n\
            \x20   loopback loop $iso_path\n\
            \x20   set root=(loop)\n\
            \x20   configfile /boot/grub/loopback.cfg\n\
            }}\n",
            uuid = data_uuid,
            iso = iso_rel,
        );
        std::fs::write("/etc/grub.d/40_custom", format!("{custom}{menuentry}"))
            .map_err(|e| fail(format!("write 40_custom: {e}")))?;
        // chmod +x
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = std::fs::Permissions::from_mode(0o755);
            let _ = std::fs::set_permissions("/etc/grub.d/40_custom", perms);
        }

        // 3. update-grub
        let ug = Command::new("update-grub")
            .status()
            .map_err(|e| fail(format!("update-grub spawn: {e}")))?;
        if !ug.success() {
            return Err(fail("update-grub failed"));
        }

        // 4. grub-reboot agentos-reinstall (one-shot)
        let gr = Command::new("grub-reboot")
            .arg("agentos-reinstall")
            .status()
            .map_err(|e| fail(format!("grub-reboot spawn: {e}")))?;
        if !gr.success() {
            return Err(fail("grub-reboot agentos-reinstall failed"));
        }

        let result = serde_json::json!({
            "iso_path": format!("/{iso_rel}"),
            "data_uuid": data_uuid,
            "data_device": data_dev,
        });
        serde_json::to_string(&result)
            .map_err(|e| fdo::Error::Failed(format!("serialization: {e}")))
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
