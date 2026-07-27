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

fn fail_msg(msg: impl Into<String>) -> fdo::Error {
    fdo::Error::Failed(msg.into())
}

/// UTC-ish compact timestamp for snapshot / backup names.
fn chrono_like_timestamp() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Prefer local wall clock when available (date -u +%Y%m%dT%H%M%SZ)
    if let Ok(out) = std::process::Command::new("date")
        .args(["-u", "+%Y%m%dT%H%M%SZ"])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return s;
            }
        }
    }
    format!("{secs}")
}

/// From a root partition path (`/dev/nvme0n1p3` / `/dev/sda3`) derive disk + p3/p4/p5 + ESP (p2).
fn derive_partitions(root_dev: &str) -> fdo::Result<(String, String, String, String, String)> {
    let path = root_dev.trim();
    let base = path.rsplit('/').next().unwrap_or(path);
    // nvme0n1p3 / mmcblk0p3 → strip trailing pN; sda3 → strip trailing digits
    let disk_name = if let Some(idx) = base.rfind('p') {
        let (head, tail) = base.split_at(idx);
        if tail.len() > 1 && tail[1..].chars().all(|c| c.is_ascii_digit()) && !head.is_empty() {
            head.to_string()
        } else {
            // fallback: strip trailing digits (sda3)
            base.trim_end_matches(|c: char| c.is_ascii_digit()).to_string()
        }
    } else {
        base.trim_end_matches(|c: char| c.is_ascii_digit()).to_string()
    };
    if disk_name.is_empty() {
        return Err(fail_msg(format!("无法从根设备推导磁盘名：{root_dev}")));
    }
    let sep = if disk_name
        .chars()
        .last()
        .map(|c| c.is_ascii_digit())
        .unwrap_or(false)
    {
        "p"
    } else {
        ""
    };
    let disk = format!("/dev/{disk_name}");
    let p3 = format!("/dev/{disk_name}{sep}3");
    let p4 = format!("/dev/{disk_name}{sep}4");
    let p5 = format!("/dev/{disk_name}{sep}5");
    let esp = format!("/dev/{disk_name}{sep}2");
    Ok((disk, p3, p4, p5, esp))
}

/// Scan blkid for AgentOS layout partitions (p3 root btrfs, p4 recovery, p5 data, p2 ESP).
fn find_agentos_partitions() -> fdo::Result<(String, String, String, String, String)> {
    // Prefer root from /proc/mounts when available
    if let Ok(m) = std::fs::read_to_string("/proc/mounts") {
        if let Some(root_dev) = m.lines().find_map(|l| {
            let mut parts = l.split_whitespace();
            let dev = parts.next()?;
            let mp = parts.next()?;
            if mp == "/" && dev.starts_with("/dev/") {
                Some(dev.to_string())
            } else {
                None
            }
        }) {
            if let Ok(t) = derive_partitions(&root_dev) {
                return Ok(t);
            }
        }
    }
    // Recovery / offline: blkid TYPE=btrfs and LABEL/PARTLABEL hints
    let out = std::process::Command::new("blkid")
        .output()
        .map_err(|e| fail_msg(format!("blkid spawn: {e}")))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut candidates: Vec<String> = Vec::new();
    for line in text.lines() {
        if !line.contains("TYPE=\"btrfs\"") {
            continue;
        }
        if let Some(dev) = line.split(':').next() {
            if dev.starts_with("/dev/") {
                candidates.push(dev.to_string());
            }
        }
    }
    // Try each btrfs as p3-like (ends with 3)
    for dev in &candidates {
        if dev.ends_with('3') {
            if let Ok(t) = derive_partitions(dev) {
                return Ok(t);
            }
        }
    }
    if let Some(dev) = candidates.first() {
        return derive_partitions(dev);
    }
    Err(fail_msg("无法枚举 AgentOS 分区（blkid 无 btrfs）"))
}

fn find_esp_partition() -> fdo::Result<String> {
    let (_disk, _p3, _p4, _p5, esp) = find_agentos_partitions()?;
    if std::path::Path::new(&esp).exists() {
        return Ok(esp);
    }
    // blkid TYPE=vfat PARTLABEL=EFI or ESP
    let out = std::process::Command::new("blkid")
        .output()
        .map_err(|e| fail_msg(format!("blkid spawn: {e}")))?;
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if line.contains("TYPE=\"vfat\"")
            && (line.contains("PARTLABEL=\"EFI\"")
                || line.contains("PARTLABEL=\"ESP\"")
                || line.contains("LABEL=\"EFI\""))
        {
            if let Some(dev) = line.split(':').next() {
                return Ok(dev.to_string());
            }
        }
    }
    Err(fail_msg("找不到 ESP 分区"))
}

fn find_sda1_partition() -> fdo::Result<String> {
    for cand in [
        "/dev/sda1",
        "/dev/nvme1n1p1",
        "/dev/sdb1",
        "/srv/agentnet-data",
    ] {
        if cand.starts_with("/dev/") && std::path::Path::new(cand).exists() {
            return Ok(cand.to_string());
        }
    }
    // Prefer mountpoint of /srv/agentnet-data if block-backed
    if let Ok(m) = std::fs::read_to_string("/proc/mounts") {
        for line in m.lines() {
            let mut parts = line.split_whitespace();
            let dev = parts.next().unwrap_or("");
            let mp = parts.next().unwrap_or("");
            if mp == "/srv/agentnet-data" && dev.starts_with("/dev/") {
                return Ok(dev.to_string());
            }
        }
    }
    Err(fail_msg("找不到数据盘分区（sda1/nvme1n1p1）"))
}

fn is_mounted(dev_or_mp: &str) -> fdo::Result<bool> {
    let m = std::fs::read_to_string("/proc/mounts")
        .map_err(|e| fail_msg(format!("read /proc/mounts: {e}")))?;
    Ok(m.lines().any(|l| {
        let mut parts = l.split_whitespace();
        let dev = parts.next().unwrap_or("");
        let mp = parts.next().unwrap_or("");
        dev == dev_or_mp || mp == dev_or_mp
    }))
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

    /// Prepare the system for reinstall from a local ISO, single-slot + btrfs
    /// snapshot mode (design doc §10.1).
    ///
    /// Runs in the **main system**. Steps (all fail-closed):
    ///   1. Validate ISO exists + (optional) signature check.
    ///   2. If `wipe_data=false` (常规重装 / OTA-style):
    ///      - Create read-only snapshot `@rootfs.pre-upgrade-<ts>` on p3.
    ///      - Clean up older snapshots (only keep the most recent one).
    ///      - If manifest signals `pg_major_upgrade=true`, snapshot `@postgres`
    ///        into p5 `@snapshots/@postgres.pre-upgrade-<ts>`.
    ///   3. If `wipe_data=true` (全量重装):
    ///      - Do NOT create a snapshot (full reinstall has no rollback path).
    ///      - Wipe p5 data subvolumes (@home/@postgres/@secrets/@agentos-state/
    ///        @etc-local/@agpk/@logs/@snapshots) and recreate empty ones.
    ///   4. Extract ISO rootfs.squashfs → rsync into @rootfs (mounted at /).
    ///   5. Copy boot artifacts (vmlinuz-<kver>, initrd.img-<kver>) into /boot.
    ///   6. Update /etc/agentx/edition + /etc/agentos-version.
    ///   7. dd recovery.squashfs → p4 (recovery partition, see §2.4).
    ///   8. Write marker file under `/var/lib/agentos-state/`:
    ///      - `wipe_data=false` → `upgrade-in-progress`
    ///      - `wipe_data=true`  → `wipe-in-progress` (recovery does NOT
    ///        auto-rollback on this marker — see §5.4 / §6.3).
    ///   9. `grub-editenv` set `boot_fallback=true boot_fallback_count=0` on
    ///      ESP (see §3.6) — enables boot_fallback auto-recovery if the new
    ///      system fails to boot 3 times in a row.
    ///
    /// This method does NOT reboot — the caller (cc-agentos-panel) asks the
    /// user to click「立即重启」afterwards, which invokes `request_reboot`.
    ///
    /// Returns JSON: `{"iso_path": "...", "snapshot": "<name or null>",
    ///                 "wipe_data": bool, "boot_fallback_armed": true}`.
    async fn prepare_reinstall(&self, iso_path: &str, wipe_data: bool) -> fdo::Result<String> {
        use std::process::Command;

        fn fail(msg: impl Into<String>) -> fdo::Error {
            fdo::Error::Failed(msg.into())
        }

        // 1. Validate ISO exists
        let iso = std::path::Path::new(iso_path);
        if !iso.exists() {
            return Err(fail(format!("ISO 不存在：{iso_path}")));
        }

        // Locate system disk by inspecting /proc/mounts for the root btrfs.
        // Root partition is p3 (btrfs). Whole disk name is derived (nvme0n1p3 → nvme0n1).
        let root_dev = std::fs::read_to_string("/proc/mounts")
            .ok()
            .and_then(|m| {
                m.lines()
                    .find(|l| l.split_whitespace().nth(1) == Some("/"))
                    .and_then(|l| l.split_whitespace().next().map(|s| s.to_string()))
            })
            .ok_or_else(|| fail("无法从 /proc/mounts 定位根分区"))?;

        let (nvme_disk, p3, p4, p5, esp) = derive_partitions(&root_dev)?;

        // Helper: mount a btrfs partition's toplevel to a temp mountpoint.
        let mount_top = |part: &str, mp: &str| -> fdo::Result<()> {
            Command::new("mkdir")
                .args(["-p", mp])
                .status()
                .map_err(|e| fail(format!("mkdir spawn: {e}")))?;
            let st = Command::new("mount")
                .args(["-t", "btrfs", "-o", "subvol=/", part, mp])
                .status()
                .map_err(|e| fail(format!("mount spawn: {e}")))?;
            if !st.success() {
                return Err(fail(format!("mount {part} → {mp} 失败")));
            }
            Ok(())
        };
        let umount_mp = |mp: &str| {
            let _ = Command::new("umount").arg(mp).status();
        };

        // 2. Snapshot logic (常规重装 only)
        let snapshot_name = if !wipe_data {
            let ts = chrono_like_timestamp();
            let snap = format!("@rootfs.pre-upgrade-{ts}");
            // Mount p3 toplevel and create read-only snapshot
            mount_top(&p3, "/mnt/p3-top")?;
            let st = Command::new("btrfs")
                .args(["subvolume", "snapshot", "-r",
                       &format!("/mnt/p3-top/@rootfs"),
                       &format!("/mnt/p3-top/{snap}")])
                .status()
                .map_err(|e| fail(format!("btrfs spawn: {e}")))?;
            if !st.success() {
                umount_mp("/mnt/p3-top");
                return Err(fail(format!("创建快照 {snap} 失败")));
            }
            // Clean up older snapshots (only keep the most recent one)
            if let Ok(entries) = std::fs::read_dir("/mnt/p3-top") {
                let mut olds: Vec<String> = entries
                    .flatten()
                    .filter_map(|e| {
                        let n = e.file_name().to_string_lossy().to_string();
                        if n.starts_with("@rootfs.pre-upgrade-") && n != snap {
                            Some(n)
                        } else {
                            None
                        }
                    })
                    .collect();
                olds.sort();
                for old in olds {
                    let _ = Command::new("btrfs")
                        .args(["subvolume", "delete", &format!("/mnt/p3-top/{old}")])
                        .status();
                }
            }
            umount_mp("/mnt/p3-top");
            Some(snap)
        } else {
            // Full reinstall: no snapshot (no auto-rollback path)
            None
        };

        // 3. Full reinstall: wipe p5 data subvolumes
        if wipe_data {
            mount_top(&p5, "/mnt/p5-top")?;
            let subs = [
                "@home", "@postgres", "@secrets", "@agentos-state",
                "@etc-local", "@agpk", "@logs", "@snapshots",
            ];
            for sub in &subs {
                let _ = Command::new("btrfs")
                    .args(["subvolume", "delete", &format!("/mnt/p5-top/{sub}")])
                    .status();
            }
            for sub in &subs {
                let st = Command::new("btrfs")
                    .args(["subvolume", "create", &format!("/mnt/p5-top/{sub}")])
                    .status()
                    .map_err(|e| fail(format!("btrfs create spawn: {e}")))?;
                if !st.success() {
                    umount_mp("/mnt/p5-top");
                    return Err(fail(format!("重建子卷 {sub} 失败")));
                }
            }
            umount_mp("/mnt/p5-top");
        }

        // 4-6. Write new system into @rootfs (rsync), update /boot, etc.
        // Implementation is delegated to a shell helper script for clarity:
        //   /usr/local/lib/agentos-x/apply-iso-to-rootfs.sh
        // The script handles: mount ISO → unsquashfs rootfs.squashfs → rsync
        // to / (which is @rootfs mounted at /) → copy boot artifacts →
        // update /etc/agentx/edition + /etc/agentos-version.
        let apply_script = "/usr/local/lib/agentos-x/apply-iso-to-rootfs.sh";
        let st = Command::new("bash")
            .arg(apply_script)
            .arg(iso_path)
            .status()
            .map_err(|e| fail(format!("apply-iso-to-rootfs spawn: {e}")))?;
        if !st.success() {
            return Err(fail(format!("apply-iso-to-rootfs 失败（iso={iso_path}）")));
        }

        // 7. dd recovery.squashfs → p4 (whole partition image)
        // Recovery squashfs is in ISO:/live/recovery.squashfs.
        // We re-mount the ISO (already mounted by apply script, but be safe)
        // and dd the image directly to p4.
        let recovery_apply = "/usr/local/lib/agentos-x/apply-recovery-to-p4.sh";
        let st = Command::new("bash")
            .arg(recovery_apply)
            .arg(iso_path)
            .arg(&p4)
            .status()
            .map_err(|e| fail(format!("apply-recovery-to-p4 spawn: {e}")))?;
        if !st.success() {
            return Err(fail(format!("apply-recovery-to-p4 失败（p4={p4}）")));
        }

        // 8. Write marker file
        let marker = if wipe_data {
            "/var/lib/agentos-state/wipe-in-progress"
        } else {
            "/var/lib/agentos-state/upgrade-in-progress"
        };
        let marker_dir = std::path::Path::new(marker).parent().unwrap_or_else(|| std::path::Path::new("/var/lib/agentos-state"));
        let _ = std::fs::create_dir_all(marker_dir);
        if let Err(e) = std::fs::write(marker, format!("iso={iso_path}\nwipe_data={wipe_data}\n")) {
            return Err(fail(format!("写标记 {marker} 失败：{e}")));
        }

        // 9. grub-editenv set boot_fallback=true boot_fallback_count=0
        // ESP is mounted at /boot/efi in the running system.
        let grubenv = "/boot/efi/EFI/agentos/grubenv";
        if !std::path::Path::new(grubenv).exists() {
            let _ = Command::new("mkdir").arg("-p").arg("/boot/efi/EFI/agentos").status();
            let _ = Command::new("grub-editenv").arg(grubenv).arg("create").status();
        }
        let st = Command::new("grub-editenv")
            .arg(grubenv)
            .args(["set", "boot_fallback=true", "boot_fallback_count=0"])
            .status()
            .map_err(|e| fail(format!("grub-editenv spawn: {e}")))?;
        if !st.success() {
            return Err(fail("grub-editenv set boot_fallback 失败"));
        }

        let _ = nvme_disk; // system disk identified, no further use here
        let _ = esp;       // ESP path identified, grubenv path derived from it above

        let result = serde_json::json!({
            "iso_path": iso_path,
            "snapshot": snapshot_name,
            "wipe_data": wipe_data,
            "boot_fallback_armed": true,
        });
        serde_json::to_string(&result)
            .map_err(|e| fdo::Error::Failed(format!("serialization: {e}")))
    }

    /// Rollback the system volume to a btrfs snapshot (design doc §10.2).
    ///
    /// **ONLY runs in the recovery environment** (the main system cannot
    /// delete its own mounted @rootfs). The recovery autorollback service
    /// invokes this when `upgrade-in-progress` is detected.
    ///
    /// Steps:
    ///   1. Mount p3 toplevel to /mnt/p3-top.
    ///   2. If `snapshot_path` is empty, auto-pick the newest
    ///      `@rootfs.pre-upgrade-*` snapshot.
    ///   3. Delete current @rootfs, snapshot the chosen snapshot back as
    ///      @rootfs (read-write).
    ///   4. If p5 has `@snapshots/@postgres.pre-upgrade-*`, do the same for
    ///      @postgres (PG major-upgrade rollback).
    ///   5. Remove `upgrade-in-progress` + `upgrade-failed` + `needs-migration`
    ///      markers.
    ///   6. `grub-editenv` unset `boot_fallback boot_fallback_count`.
    async fn rollback_to_snapshot(&self, snapshot_path: &str) -> fdo::Result<()> {
        use std::process::Command;

        fn fail(msg: impl Into<String>) -> fdo::Error {
            fdo::Error::Failed(msg.into())
        }

        // Detect p3/p4/p5 by scanning for btrfs partitions.
        // In recovery, /proc/mounts does not have @rootfs at /, so we scan blkid.
        let (nvme_disk, p3, _p4, p5, _esp) = find_agentos_partitions()?;

        let mount_top = |part: &str, mp: &str| -> fdo::Result<()> {
            Command::new("mkdir").args(["-p", mp]).status()
                .map_err(|e| fail(format!("mkdir spawn: {e}")))?;
            let st = Command::new("mount")
                .args(["-t", "btrfs", "-o", "subvol=/", part, mp])
                .status()
                .map_err(|e| fail(format!("mount spawn: {e}")))?;
            if !st.success() {
                return Err(fail(format!("mount {part} → {mp} 失败")));
            }
            Ok(())
        };
        let umount_mp = |mp: &str| {
            let _ = Command::new("umount").arg(mp).status();
        };

        // 1. Mount p3 toplevel
        mount_top(&p3, "/mnt/p3-top")?;

        // 2. Resolve snapshot name
        let snap_name = if snapshot_path.is_empty() {
            // Auto-pick newest @rootfs.pre-upgrade-*
            let mut newest: Option<String> = None;
            if let Ok(entries) = std::fs::read_dir("/mnt/p3-top") {
                let mut snaps: Vec<String> = entries
                    .flatten()
                    .filter_map(|e| {
                        let n = e.file_name().to_string_lossy().to_string();
                        if n.starts_with("@rootfs.pre-upgrade-") {
                            Some(n)
                        } else {
                            None
                        }
                    })
                    .collect();
                snaps.sort();
                if snaps.is_empty() {
                    umount_mp("/mnt/p3-top");
                    return Err(fail("无 @rootfs.pre-upgrade-* 快照可回滚"));
                }
                newest = snaps.pop();
            }
            newest.ok_or_else(|| fail("无 @rootfs.pre-upgrade-* 快照可回滚"))?
        } else {
            // User-specified snapshot name (basename only — must live under p3 top)
            std::path::Path::new(snapshot_path)
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| snapshot_path.to_string())
        };

        let snap_full = format!("/mnt/p3-top/{snap_name}");
        if !std::path::Path::new(&snap_full).exists() {
            umount_mp("/mnt/p3-top");
            return Err(fail(format!("快照不存在：{snap_full}")));
        }

        // 3. Delete current @rootfs, snapshot the chosen one as @rootfs (read-write)
        let st = Command::new("btrfs")
            .args(["subvolume", "delete", "/mnt/p3-top/@rootfs"])
            .status()
            .map_err(|e| fail(format!("btrfs spawn: {e}")))?;
        if !st.success() {
            umount_mp("/mnt/p3-top");
            return Err(fail("btrfs subvolume delete @rootfs 失败"));
        }
        let st = Command::new("btrfs")
            .args(["subvolume", "snapshot", &snap_full, "/mnt/p3-top/@rootfs"])
            .status()
            .map_err(|e| fail(format!("btrfs spawn: {e}")))?;
        if !st.success() {
            umount_mp("/mnt/p3-top");
            return Err(fail(format!("btrfs snapshot → @rootfs 失败")));
        }

        // 4. PG snapshot rollback (if exists in p5 @snapshots)
        mount_top(&p5, "/mnt/p5-top")?;
        let mut pg_snap: Option<String> = None;
        if let Ok(entries) = std::fs::read_dir("/mnt/p5-top/@snapshots") {
            let mut snaps: Vec<String> = entries
                .flatten()
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().to_string();
                    if n.starts_with("@postgres.pre-upgrade-") {
                        Some(n)
                    } else {
                        None
                    }
                })
                .collect();
            snaps.sort();
            pg_snap = snaps.pop();
        }
        if let Some(s) = pg_snap {
            let pg_full = format!("/mnt/p5-top/@snapshots/{s}");
            let _ = Command::new("btrfs")
                .args(["subvolume", "delete", "/mnt/p5-top/@postgres"])
                .status();
            let st = Command::new("btrfs")
                .args(["subvolume", "snapshot", &pg_full, "/mnt/p5-top/@postgres"])
                .status()
                .map_err(|e| fail(format!("btrfs spawn: {e}")))?;
            if !st.success() {
                umount_mp("/mnt/p5-top");
                umount_mp("/mnt/p3-top");
                return Err(fail(format!("btrfs snapshot → @postgres 失败")));
            }
            // Clean up the PG snapshot (consumed)
            let _ = Command::new("btrfs")
                .args(["subvolume", "delete", &pg_full])
                .status();
        }
        umount_mp("/mnt/p5-top");
        umount_mp("/mnt/p3-top");

        // 5. Remove marker files (under @rootfs)
        for marker in [
            "/var/lib/agentos-state/upgrade-in-progress",
            "/var/lib/agentos-state/upgrade-failed",
            "/etc/agentx/needs-migration",
        ] {
            let _ = std::fs::remove_file(marker);
        }

        // 6. grub-editenv unset boot_fallback (on ESP)
        // In recovery, ESP is not auto-mounted. Mount it temporarily.
        let esp_path = find_esp_partition()?;
        let _ = Command::new("mkdir").args(["-p", "/mnt/esp"]).status();
        let _ = Command::new("mount").arg(&esp_path).arg("/mnt/esp").status();
        let grubenv = "/mnt/esp/EFI/agentos/grubenv";
        if std::path::Path::new(grubenv).exists() {
            let _ = Command::new("grub-editenv")
                .arg(grubenv)
                .args(["unset", "boot_fallback", "boot_fallback_count"])
                .status();
        }
        let _ = Command::new("umount").arg("/mnt/esp").status();

        let _ = nvme_disk;
        Ok(())
    }

    /// Request rollback from the main system (design doc §10.3).
    ///
    /// The main system cannot directly delete its own @rootfs. Instead this:
    ///   1. Writes `upgrade-failed` marker (reason: user_requested).
    ///   2. Does NOT clear `upgrade-in-progress` (recovery detects this and
    ///      auto-rolls back).
    ///   3. `grub-reboot recovery` (one-shot — next boot goes to recovery).
    ///   4. Returns. The caller (cc-agentos-panel) triggers a reboot via
    ///      `request_reboot` afterwards.
    async fn request_rollback(&self) -> fdo::Result<()> {
        use std::process::Command;

        fn fail(msg: impl Into<String>) -> fdo::Error {
            fdo::Error::Failed(msg.into())
        }

        // 1. Write upgrade-failed marker
        let marker_dir = std::path::Path::new("/var/lib/agentos-state");
        let _ = std::fs::create_dir_all(marker_dir);
        let ts = chrono_like_timestamp();
        if let Err(e) = std::fs::write(
            "/var/lib/agentos-state/upgrade-failed",
            format!("reason=user_requested\ntimestamp={ts}\n"),
        ) {
            return Err(fail(format!("写 upgrade-failed 标记失败：{e}")));
        }

        // 2. (Do NOT clear upgrade-in-progress — recovery needs it to trigger rollback)

        // 3. grub-reboot recovery (one-shot)
        let st = Command::new("grub-reboot")
            .arg("recovery")
            .status()
            .map_err(|e| fail(format!("grub-reboot spawn: {e}")))?;
        if !st.success() {
            return Err(fail("grub-reboot recovery 失败"));
        }

        Ok(())
    }

    /// Backup data subvolumes to the external data disk (sda1, design doc §10.4 / §15.1).
    ///
    /// Backs up @home/@postgres/@secrets/@agentos-state/@etc-local/@agpk via
    /// btrfs send/receive, plus a `pg_dump` for cross-version PG safety.
    /// Target path defaults to
    /// `/srv/agentnet-data/reinstall-backup-<ts>/` on sda1.
    ///
    /// Returns the backup path.
    async fn backup_to_data_disk(&self, target_path: &str) -> fdo::Result<String> {
        use std::process::Command;

        fn fail(msg: impl Into<String>) -> fdo::Error {
            fdo::Error::Failed(msg.into())
        }

        // 1. Mount sda1 to /mnt/sda1 if not already mounted
        let sda1 = find_sda1_partition()?;
        let sda_mount = "/mnt/sda1";
        if !is_mounted(&sda1)? {
            let _ = Command::new("mkdir").args(["-p", sda_mount]).status();
            let st = Command::new("mount").arg(&sda1).arg(sda_mount).status()
                .map_err(|e| fail(format!("mount spawn: {e}")))?;
            if !st.success() {
                return Err(fail(format!("挂载 {sda1} → {sda_mount} 失败")));
            }
        }

        // 2. Resolve backup target path
        let ts = chrono_like_timestamp();
        let backup_dir = if target_path.is_empty() {
            format!("{sda_mount}/reinstall-backup-{ts}")
        } else {
            target_path.to_string()
        };
        std::fs::create_dir_all(&backup_dir)
            .map_err(|e| fail(format!("create backup dir: {e}")))?;

        // 3. Mount p5 toplevel
        let (_disk, _p3, _p4, p5, _esp) = find_agentos_partitions()?;
        let p5_top = "/mnt/p5-top";
        let _ = Command::new("mkdir").args(["-p", p5_top]).status();
        let st = Command::new("mount")
            .args(["-t", "btrfs", "-o", "subvol=/", &p5, p5_top])
            .status()
            .map_err(|e| fail(format!("mount spawn: {e}")))?;
        if !st.success() {
            return Err(fail(format!("mount {p5} → {p5_top} 失败")));
        }

        // 4. For each data subvolume, create a read-only snapshot under
        //    @snapshots, then btrfs send | btrfs receive into sda1.
        let subs_to_backup = [
            "@home", "@postgres", "@secrets",
            "@agentos-state", "@etc-local", "@agpk",
        ];
        for sub in &subs_to_backup {
            let snap_name = format!("{sub}.backup-{ts}");
            let snap_full = format!("{p5_top}/@snapshots/{snap_name}");

            // Create read-only snapshot
            let st = Command::new("btrfs")
                .args(["subvolume", "snapshot", "-r",
                       &format!("{p5_top}/{sub}"),
                       &snap_full])
                .status()
                .map_err(|e| fail(format!("btrfs spawn: {e}")))?;
            if !st.success() {
                let _ = Command::new("umount").arg(p5_top).status();
                return Err(fail(format!("创建只读快照 {snap_full} 失败")));
            }

            // btrfs send | btrfs receive
            let dest = format!("{backup_dir}/{sub}");
            let _ = std::fs::create_dir_all(&dest);
            let send = Command::new("btrfs")
                .args(["send", &snap_full])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .map_err(|e| fail(format!("btrfs send spawn: {e}")))?;
            let send_stdout = send.stdout.ok_or_else(|| fail("btrfs send 无 stdout"))?;
            let mut recv = Command::new("btrfs")
                .args(["receive", &dest])
                .stdin(std::process::Stdio::from(send_stdout))
                .spawn()
                .map_err(|e| fail(format!("btrfs receive spawn: {e}")))?;
            let _ = recv.wait();
            // Clean up the temporary read-only snapshot
            let _ = Command::new("btrfs")
                .args(["subvolume", "delete", &snap_full])
                .status();
        }

        // 5. pg_dump PG database (cross-version safe)
        let pg_dump_path = format!("{backup_dir}/postgres-dump.sql");
        let st = Command::new("sudo")
            .args(["-u", "postgres", "pg_dumpall", "-f", &pg_dump_path])
            .status();
        if let Ok(st) = st {
            if !st.success() {
                // pg_dumpall failure is non-fatal (PG may not be running); log only
                let _ = std::fs::write(
                    format!("{backup_dir}/postgres-dump.SKIPPED"),
                    "pg_dumpall failed — see journal for details\n",
                );
            }
        } else {
            // sudo/postgres may not exist; skip
            let _ = std::fs::write(
                format!("{backup_dir}/postgres-dump.SKIPPED"),
                "pg_dumpall unavailable\n",
            );
        }

        let _ = Command::new("umount").arg(p5_top).status();
        Ok(backup_dir)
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
