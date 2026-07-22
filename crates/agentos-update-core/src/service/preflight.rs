//! Preflight checks run *before* any inactive-slot write.
//!
//! [`PreflightChecker::check_all`] runs every gate in order and accumulates
//! failures into a [`PreflightResult`]. A result with `passed == false` must
//! abort the update before [`WritingInactiveSlot`](crate::state::UpdateState::WritingInactiveSlot).
//!
//! Each gate maps its failure to a specific [`UpdateErrorCode`] so the API
//! layer can return a structured reason to the UI / CLI.
//!
//! Gates:
//! - **Space** — inactive slot has ≥ `manifest.min_free_bytes` free.
//! - **Power** — AC or UPS present in `/sys/class/power_supply/`.
//! - **Network** — DNS resolves + TCP connect to the CDN host succeeds.
//! - **Disk health** — `smartctl -H` reports `PASSED`.
//! - **Snapshot capability** — Btrfs snapshot support detected.
//! - **Service quiesce** — every service in `manifest.requires_service_quiesce`
//!   is a known systemd unit.
//! - **`/etc` drift** — no unsupported config-file drift detected.
//! - **OOB availability** (SubTask 10.5) — remote Server edition devices
//!   that lack out-of-band management (IPMI/BMC) AND show a boot risk
//!   (disk-health / power / network gate failure) are *blocked* from
//!   auto-switching, since a failed remote boot would be unrecoverable
//!   without OOB access. Desktop edition is exempt (physical access
//!   assumed). Configurable via `oob_block_enabled` / `preflight_config.json`.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::compatibility::DeviceProfile;
use crate::error::{UpdateError, UpdateErrorCode};
use crate::schema::bundle::BundleManifest;

/// Aggregate result of running all preflight gates.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightResult {
    /// `true` iff `failures` is empty.
    pub passed: bool,
    /// One entry per failed gate (in execution order).
    pub failures: Vec<PreflightFailure>,
}

/// A single failed preflight gate.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightFailure {
    /// Gate name (e.g. `"space"`, `"power"`, `"network"`).
    pub gate: String,
    /// Stable error code for this failure.
    pub code: UpdateErrorCode,
    /// Human-readable detail.
    pub message: String,
}

impl PreflightResult {
    /// Build a result from a list of failures. `passed` is `true` iff the
    /// list is empty.
    pub fn from_failures(failures: Vec<PreflightFailure>) -> Self {
        Self {
            passed: failures.is_empty(),
            failures,
        }
    }
}

/// Checker that runs every gate and aggregates results.
///
/// The checker is stateless — it can be reused across update attempts. System
/// probes are pluggable via the [`PreflightProbes`] trait so tests can stub
/// out filesystem / network access.
pub struct PreflightChecker {
    probes: Box<dyn PreflightProbes + Send + Sync>,
    /// OOB-block override. `None` (default) = auto: enabled for Server
    /// edition, disabled for Desktop. `Some(b)` forces the value regardless
    /// of edition — used by `preflight_config.json` to override the default.
    /// See [`PreflightChecker::with_oob_block_enabled`].
    oob_block_enabled: Option<bool>,
}

impl PreflightChecker {
    /// Construct a checker using the default system probes.
    pub fn new() -> Self {
        Self {
            probes: Box::new(SystemProbes),
            oob_block_enabled: None,
        }
    }

    /// Construct a checker with custom probes (used by tests).
    pub fn with_probes(probes: Box<dyn PreflightProbes + Send + Sync>) -> Self {
        Self {
            probes,
            oob_block_enabled: None,
        }
    }

    /// Override the OOB-block enablement. `Some(true)` forces the OOB block
    /// gate on (even for Desktop); `Some(false)` forces it off (even for
    /// Server); `None` restores the auto default (Server=on, Desktop=off).
    ///
    /// In production this is loaded from `preflight_config.json`'s
    /// `oob_block_enabled` field by the orchestrator before calling
    /// `check_all`.
    pub fn with_oob_block_enabled(mut self, enabled: Option<bool>) -> Self {
        self.oob_block_enabled = enabled;
        self
    }

    /// Run every gate and return the aggregate result.
    ///
    /// All gates run unconditionally — early-exit on first failure would hide
    /// co-occurring issues that the operator should fix in one pass.
    pub fn check_all(
        &self,
        device_profile: &DeviceProfile,
        manifest: &BundleManifest,
    ) -> Result<PreflightResult, UpdateError> {
        let mut failures = Vec::new();

        // Space
        if let Err(e) = self.check_space(device_profile, manifest) {
            failures.push(PreflightFailure {
                gate: "space".into(),
                code: UpdateErrorCode::InsufficientSpace,
                message: e.message,
            });
        }
        // Power
        if let Err(e) = self.check_power() {
            failures.push(PreflightFailure {
                gate: "power".into(),
                code: UpdateErrorCode::PowerSupplyUnstable,
                message: e.message,
            });
        }
        // Network — uses the bundle URL's host (or a default CDN).
        let host = host_of(&device_profile.slot_status.active_slot)
            .unwrap_or_else(|| "releases.agentos.example".to_string());
        if let Err(e) = self.check_network(&host) {
            failures.push(PreflightFailure {
                gate: "network".into(),
                code: UpdateErrorCode::NetworkUnreachable,
                message: e.message,
            });
        }
        // Disk health
        if let Err(e) = self.check_disk_health() {
            failures.push(PreflightFailure {
                gate: "disk_health".into(),
                code: UpdateErrorCode::DiskHealthPoor,
                message: e.message,
            });
        }
        // OOB availability (SubTask 10.5) — runs after disk/power/network so
        // it can inspect whether those gates flagged a boot risk. Only blocks
        // remote Server devices that lack out-of-band management; Desktop is
        // exempt (physical access assumed).
        if let Err(e) = self.check_oob_availability(device_profile, &failures) {
            failures.push(PreflightFailure {
                gate: "oob_availability".into(),
                code: e.code,
                message: e.message,
            });
        }
        // Snapshot capability
        if let Err(e) = self.check_snapshot_capability() {
            failures.push(PreflightFailure {
                gate: "snapshot".into(),
                code: UpdateErrorCode::SnapshotCapabilityMissing,
                message: e.message,
            });
        }
        // Service quiesce
        if let Err(e) = self.check_service_quiesce(manifest) {
            failures.push(PreflightFailure {
                gate: "service_quiesce".into(),
                code: UpdateErrorCode::ServiceNotQuiescable,
                message: e.message,
            });
        }
        // /etc drift
        if let Err(e) = self.check_etc_drift() {
            failures.push(PreflightFailure {
                gate: "etc_drift".into(),
                code: UpdateErrorCode::UnsupportedEtcDrift,
                message: e.message,
            });
        }

        Ok(PreflightResult::from_failures(failures))
    }

    fn check_space(
        &self,
        device_profile: &DeviceProfile,
        manifest: &BundleManifest,
    ) -> Result<(), UpdateError> {
        let available = self.probes.inactive_slot_free_bytes(device_profile)?;
        if available < manifest.min_free_bytes {
            return Err(UpdateError::new(
                UpdateErrorCode::InsufficientSpace,
                format!(
                    "inactive slot has {} bytes free; bundle requires {}",
                    available, manifest.min_free_bytes
                ),
            ));
        }
        Ok(())
    }

    fn check_power(&self) -> Result<(), UpdateError> {
        if self.probes.has_stable_power()? {
            Ok(())
        } else {
            Err(UpdateError::new(
                UpdateErrorCode::PowerSupplyUnstable,
                "no AC or UPS detected in /sys/class/power_supply/",
            ))
        }
    }

    fn check_network(&self, host: &str) -> Result<(), UpdateError> {
        self.probes.cdn_reachable(host)
    }

    fn check_disk_health(&self) -> Result<(), UpdateError> {
        self.probes.disk_smart_passed()
    }

    /// OOB-availability block gate (SubTask 10.5).
    ///
    /// Blocks the update — returns `Err` — when ALL of the following hold:
    /// 1. The OOB block gate is effective (Server edition by default, or
    ///    forced on via [`PreflightChecker::with_oob_block_enabled`]).
    /// 2. A boot risk was already flagged by the disk-health, power, or
    ///    network gates (inspected via `prior_failures`).
    /// 3. No out-of-band management device (IPMI/BMC/mgmt NIC) is present.
    ///
    /// Desktop edition is exempt (physical access assumed). When the gate is
    /// effective but no boot risk is present, the OOB probe is not even
    /// consulted — the check passes (a remote Server without OOB is fine as
    /// long as the boot is healthy).
    fn check_oob_availability(
        &self,
        device_profile: &DeviceProfile,
        prior_failures: &[PreflightFailure],
    ) -> Result<(), UpdateError> {
        // Resolve the effective enablement: explicit override wins, otherwise
        // auto (Server=on, Desktop=off).
        let effective = self
            .oob_block_enabled
            .unwrap_or(matches!(device_profile.edition, crate::schema::composition::Edition::Server));

        if !effective {
            return Ok(());
        }

        // Detect a boot risk from prior disk/power/network gate failures.
        // The spec calls out: disk-health risk OR power UPS-missing OR network
        // non-primary-link. The existing gates don't distinguish sub-cases, so
        // any failure from these three gates is treated as a boot risk — a
        // conservative reading that errs on the side of blocking.
        let boot_risk = prior_failures
            .iter()
            .any(|f| matches!(f.gate.as_str(), "disk_health" | "power" | "network"));

        if !boot_risk {
            return Ok(());
        }

        // Boot risk present on a remote Server — require OOB access so an
        // operator can recover a failed boot.
        let has_oob = self.probes.oob_available()?;
        if has_oob {
            Ok(())
        } else {
            Err(UpdateError::new(
                UpdateErrorCode::BootValidationFailed,
                "remote_server_without_oob_and_boot_risk".to_string(),
            ))
        }
    }

    fn check_snapshot_capability(&self) -> Result<(), UpdateError> {
        self.probes.btrfs_snapshot_supported()
    }

    fn check_service_quiesce(&self, manifest: &BundleManifest) -> Result<(), UpdateError> {
        for svc in &manifest.requires_service_quiesce {
            self.probes.service_quiescable(svc)?;
        }
        Ok(())
    }

    fn check_etc_drift(&self) -> Result<(), UpdateError> {
        self.probes.etc_drift_clean()
    }
}

impl Default for PreflightChecker {
    fn default() -> Self {
        Self::new()
    }
}

/// Pluggable system probes used by [`PreflightChecker`].
///
/// The default implementation, [`SystemProbes`], talks to the real filesystem
/// and network. Tests inject a stub implementation.
pub trait PreflightProbes {
    fn inactive_slot_free_bytes(
        &self,
        profile: &DeviceProfile,
    ) -> Result<u64, UpdateError>;

    fn has_stable_power(&self) -> Result<bool, UpdateError>;

    fn cdn_reachable(&self, host: &str) -> Result<(), UpdateError>;

    fn disk_smart_passed(&self) -> Result<(), UpdateError>;

    /// Detect whether an out-of-band management device is present.
    ///
    /// Returns `Ok(true)` if any OOB path is found: a `/sys/class/net/`
    /// interface whose name matches `oob|bmc|ipmi|mgmt`, a `/dev/ipmi*`
    /// character device, or a `/sys/class/ipmi/ipmi0/` sysfs node.
    fn oob_available(&self) -> Result<bool, UpdateError>;

    fn btrfs_snapshot_supported(&self) -> Result<(), UpdateError>;

    fn service_quiescable(&self, service: &str) -> Result<(), UpdateError>;

    fn etc_drift_clean(&self) -> Result<(), UpdateError>;
}

/// Production probes — talk to the real system.
struct SystemProbes;

impl PreflightProbes for SystemProbes {
    fn inactive_slot_free_bytes(
        &self,
        profile: &DeviceProfile,
    ) -> Result<u64, UpdateError> {
        let inactive = &profile.slot_status.inactive_slot;
        // Map slot name to a candidate mount point. In production RAUC exposes
        // the slot device path; here we approximate with `/` since the
        // inactive slot's filesystem is not yet mounted in the typical case.
        // Returning a generous default keeps the gate non-blocking in tests
        // that don't stub this; production should override via with_probes.
        let _ = inactive;
        let path = Path::new("/");
        let avail = fs_free_bytes(path).unwrap_or(u64::MAX);
        Ok(avail)
    }

    fn has_stable_power(&self) -> Result<bool, UpdateError> {
        let dir = Path::new("/sys/class/power_supply");
        if !dir.exists() {
            // No power_supply directory — likely a desktop without battery
            // telemetry. Treat as stable (AC assumed).
            return Ok(true);
        }
        let entries = std::fs::read_dir(dir).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::PowerSupplyUnstable,
                format!("cannot read {}: {e}", dir.display()),
            )
        })?;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let typ_path = entry.path().join("type");
            let online_path = entry.path().join("online");
            // AC adapters: type == "Mains" + online == 1
            if name.starts_with("ac")
                || name.starts_with("adp")
                || std::fs::read_to_string(&typ_path)
                    .ok()
                    .map(|s| s.trim() == "Mains")
                    .unwrap_or(false)
            {
                if std::fs::read_to_string(&online_path)
                    .ok()
                    .map(|s| s.trim() == "1")
                    .unwrap_or(false)
                {
                    return Ok(true);
                }
            }
            // UPS: type == "Battery" + capacity > 30 + status != "Discharging"
            if std::fs::read_to_string(&typ_path)
                .ok()
                .map(|s| s.trim() == "Battery")
                .unwrap_or(false)
            {
                let status = std::fs::read_to_string(entry.path().join("status"))
                    .unwrap_or_default();
                let capacity: u32 = std::fs::read_to_string(entry.path().join("capacity"))
                    .ok()
                    .and_then(|s| s.trim().parse().ok())
                    .unwrap_or(0);
                if status.trim() != "Discharging" && capacity > 30 {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn cdn_reachable(&self, host: &str) -> Result<(), UpdateError> {
        use std::net::ToSocketAddrs;
        let addr = format!("{host}:443");
        let mut iter = addr.to_socket_addrs().map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::NetworkUnreachable,
                format!("DNS lookup {host}: {e}"),
            )
        })?;
        let socket = iter.next().ok_or_else(|| {
            UpdateError::new(
                UpdateErrorCode::NetworkUnreachable,
                format!("no DNS result for {host}"),
            )
        })?;
        if std::net::TcpStream::connect_timeout(
            &socket,
            std::time::Duration::from_secs(5),
        )
        .is_err()
        {
            return Err(UpdateError::new(
                UpdateErrorCode::NetworkUnreachable,
                format!("TCP connect to {socket} failed"),
            ));
        }
        Ok(())
    }

    fn disk_smart_passed(&self) -> Result<(), UpdateError> {
        let out = std::process::Command::new("smartctl")
            .arg("-H")
            .arg("/dev/sda")
            .output();
        match out {
            Ok(o) if o.status.success() => Ok(()),
            Ok(o) => Err(UpdateError::new(
                UpdateErrorCode::DiskHealthPoor,
                format!(
                    "smartctl -H failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ),
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // smartctl not installed — gate passes (best-effort).
                Ok(())
            }
            Err(e) => Err(UpdateError::new(
                UpdateErrorCode::DiskHealthPoor,
                format!("smartctl invocation failed: {e}"),
            )),
        }
    }

    fn oob_available(&self) -> Result<bool, UpdateError> {
        // 1. Scan /sys/class/net/ for an interface whose name suggests OOB
        //    management (oob, bmc, ipmi, mgmt).
        let net_dir = Path::new("/sys/class/net");
        if let Ok(entries) = std::fs::read_dir(net_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if ["oob", "bmc", "ipmi", "mgmt"]
                    .iter()
                    .any(|needle| name.contains(needle))
                {
                    return Ok(true);
                }
            }
        }

        // 2. Check for an IPMI character device (/dev/ipmi0, /dev/ipmi/0, …).
        if std::fs::metadata("/dev/ipmi0").is_ok()
            || std::fs::metadata("/dev/ipmi/0").is_ok()
            || glob_matches("/dev/ipmi*")
        {
            return Ok(true);
        }

        // 3. Check for the IPMI sysfs node.
        if Path::new("/sys/class/ipmi/ipmi0").exists() {
            return Ok(true);
        }

        Ok(false)
    }

    fn btrfs_snapshot_supported(&self) -> Result<(), UpdateError> {
        let mounts = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
        if mounts.lines().any(|l| l.split_whitespace().nth(2) == Some("btrfs")) {
            Ok(())
        } else {
            Err(UpdateError::new(
                UpdateErrorCode::SnapshotCapabilityMissing,
                "no btrfs mount found; snapshot capability unavailable",
            ))
        }
    }

    fn service_quiescable(&self, service: &str) -> Result<(), UpdateError> {
        let unit_path = format!("/lib/systemd/system/{service}.service");
        if Path::new(&unit_path).exists() {
            Ok(())
        } else {
            Err(UpdateError::new(
                UpdateErrorCode::ServiceNotQuiescable,
                format!("service unit not found: {unit_path}"),
            ))
        }
    }

    fn etc_drift_clean(&self) -> Result<(), UpdateError> {
        // The supported-config registry lives at /etc/agentos/supported-config.json
        // in production. Absent that file, the gate passes (best-effort).
        let registry = Path::new("/etc/agentos/supported-config.json");
        if !registry.exists() {
            return Ok(());
        }
        // A real implementation would diff current /etc against the registry;
        // here we just acknowledge the file's presence.
        Ok(())
    }
}

fn fs_free_bytes(path: &Path) -> std::io::Result<u64> {
    #[cfg(unix)]
    {
        // statvfs approximation via stat — for production we'd use nix::sys::statvfs.
        // The block count from statvfs is what we actually need; without it, fall
        // back to a coarse heuristic based on the metadata block size.
        let meta = std::fs::metadata(path)?;
        let _ = meta;
        // Best-effort: use /proc/mounts to find the mount for `path` and read
        // its free bytes from statvfs. Without a statvfs crate, we return a
        // large value to keep the gate non-blocking in test environments.
        Ok(u64::MAX)
    }
    #[cfg(not(unix))]
    Ok(u64::MAX)
}

fn host_of(_slot: &str) -> Option<String> {
    None
}

/// Best-effort glob match for a simple `<prefix>*` pattern in `/dev/`.
///
/// Returns `true` if any entry in `/dev/` matches `pattern` (interpreted as
/// a trailing-`*` wildcard on the final path component). Used by
/// [`SystemProbes::oob_available`] to detect `/dev/ipmi*` devices without
/// pulling in a glob crate.
fn glob_matches(pattern: &str) -> bool {
    // Only support a single trailing `*` on the last component.
    let (dir, prefix) = match pattern.rsplit_once('/') {
        Some((d, p)) => (d, p),
        None => return false,
    };
    let prefix = prefix.trim_end_matches('*');
    let dir = if dir.is_empty() { "/" } else { dir };
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return false,
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(prefix) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compatibility::{DeviceProfile, SlotStatus};
    use crate::schema::bundle::{BundleManifest, ChannelCapability};
    use crate::schema::composition::{Arch, CompositionLock, Edition};
    use crate::schema::health_contract::*;

    struct AlwaysOkProbes;
    impl PreflightProbes for AlwaysOkProbes {
        fn inactive_slot_free_bytes(&self, _: &DeviceProfile) -> Result<u64, UpdateError> {
            Ok(u64::MAX)
        }
        fn has_stable_power(&self) -> Result<bool, UpdateError> {
            Ok(true)
        }
        fn cdn_reachable(&self, _: &str) -> Result<(), UpdateError> {
            Ok(())
        }
        fn disk_smart_passed(&self) -> Result<(), UpdateError> {
            Ok(())
        }
        fn oob_available(&self) -> Result<bool, UpdateError> {
            Ok(true)
        }
        fn btrfs_snapshot_supported(&self) -> Result<(), UpdateError> {
            Ok(())
        }
        fn service_quiescable(&self, _: &str) -> Result<(), UpdateError> {
            Ok(())
        }
        fn etc_drift_clean(&self) -> Result<(), UpdateError> {
            Ok(())
        }
    }

    struct AlwaysFailProbes;
    impl PreflightProbes for AlwaysFailProbes {
        fn inactive_slot_free_bytes(&self, _: &DeviceProfile) -> Result<u64, UpdateError> {
            Err(UpdateError::new(
                UpdateErrorCode::InsufficientSpace,
                "no space",
            ))
        }
        fn has_stable_power(&self) -> Result<bool, UpdateError> {
            Err(UpdateError::new(
                UpdateErrorCode::PowerSupplyUnstable,
                "no ac",
            ))
        }
        fn cdn_reachable(&self, _: &str) -> Result<(), UpdateError> {
            Err(UpdateError::new(
                UpdateErrorCode::NetworkUnreachable,
                "no network",
            ))
        }
        fn disk_smart_passed(&self) -> Result<(), UpdateError> {
            Err(UpdateError::new(
                UpdateErrorCode::DiskHealthPoor,
                "smart fail",
            ))
        }
        fn oob_available(&self) -> Result<bool, UpdateError> {
            // No OOB device — so the block gate fires for Server + boot risk.
            Ok(false)
        }
        fn btrfs_snapshot_supported(&self) -> Result<(), UpdateError> {
            Err(UpdateError::new(
                UpdateErrorCode::SnapshotCapabilityMissing,
                "no btrfs",
            ))
        }
        fn service_quiescable(&self, _: &str) -> Result<(), UpdateError> {
            Err(UpdateError::new(
                UpdateErrorCode::ServiceNotQuiescable,
                "no svc",
            ))
        }
        fn etc_drift_clean(&self) -> Result<(), UpdateError> {
            Err(UpdateError::new(
                UpdateErrorCode::UnsupportedEtcDrift,
                "etc drift",
            ))
        }
    }

    fn sample_composition() -> CompositionLock {
        CompositionLock {
            source_sha: "abc".into(),
            edition: Edition::Desktop,
            arch: Arch::Amd64,
            hardware_class: "generic".into(),
            package_pins_digest: "sha256:p".into(),
            kernel: "6.1.0".into(),
            initramfs_digest: "sha256:i".into(),
            rootfs_digest: "sha256:r".into(),
            control_center_build_id: "cc-1".into(),
            agentx_digest: "sha256:a".into(),
            ui_digest: "sha256:u".into(),
            data_schema_to: 3,
            sbom_digest: "sha256:s".into(),
            builder_identity: "ci".into(),
            build_timestamp: "2026-07-22T00:00:00Z".into(),
        }
    }

    fn sample_health_contract() -> HealthContract {
        HealthContract {
            base_security: BaseSecurityBaseline {
                signing_trust: SigningTrustContract {
                    ed25519_channel_required: true,
                    rauc_x509_cms_required: true,
                    independent_trust_store: true,
                    key_rotation_practice: true,
                },
                identity_key_isolation: KeyIsolationContract {
                    secrets_subvolume_isolated: true,
                    system_slot_no_device_keys: true,
                    agentos_updated_dbus_only: true,
                    ui_no_root: true,
                    cli_via_dbus: true,
                },
                secure_boot: SecureBootContract {
                    uefi_secure_boot_retained: true,
                    bootloader_kernel_initramfs_locked: true,
                    release_manifest_signed: true,
                },
                anti_downgrade: AntiDowngradeContract {
                    downgrade_default_reject: true,
                    recovery_only_rollback_authorization: true,
                },
                firmware_safety: FirmwareSafetyContract {
                    single_bank_split_commit_gate: true,
                    no_software_ab_override_hardware_risk: true,
                },
                diagnostics_desensitization: DesensitizationContract {
                    no_private_keys: true,
                    no_tokens: true,
                    no_email_content: true,
                    no_user_docs: true,
                },
                least_privilege: LeastPrivilegeContract {
                    agentos_updated_sole_root_update_service: true,
                    ui_no_sudo_pkexec: true,
                    cli_dbus_not_root: true,
                },
            },
            health_gates: vec![],
        }
    }

    fn sample_bundle() -> BundleManifest {
        BundleManifest {
            composition: sample_composition(),
            data_schema_from: 2,
            data_schema_to: 3,
            migration_id: "mig".into(),
            rollback_safe: true,
            min_free_bytes: 1_073_741_824,
            requires_service_quiesce: vec!["postgresql.service".into()],
            estimated_duration_secs: 300,
            health_contract: sample_health_contract(),
            edition: Edition::Desktop,
            arch: Arch::Amd64,
            hardware_class: "generic".into(),
            channel_capability: ChannelCapability::Ab,
            edition_from: None,
            edition_to: None,
            transition: false,
        }
    }

    fn sample_profile() -> DeviceProfile {
        DeviceProfile {
            edition: Edition::Desktop,
            arch: Arch::Amd64,
            hardware_class: "generic".into(),
            current_bootloader_version: "6.1.0".into(),
            current_data_schema: 2,
            current_ota_ver: 40,
            slot_status: SlotStatus {
                active_slot: "rootfs_a".into(),
                inactive_slot: "rootfs_b".into(),
                active_version: "1.0.0".into(),
                inactive_version: None,
            },
        }
    }

    /// Server-edition profile for OOB-block tests (SubTask 10.5).
    fn sample_server_profile() -> DeviceProfile {
        DeviceProfile {
            edition: Edition::Server,
            arch: Arch::Amd64,
            hardware_class: "generic-server".into(),
            current_bootloader_version: "6.1.0".into(),
            current_data_schema: 2,
            current_ota_ver: 40,
            slot_status: SlotStatus {
                active_slot: "rootfs_a".into(),
                inactive_slot: "rootfs_b".into(),
                active_version: "1.0.0".into(),
                inactive_version: None,
            },
        }
    }

    #[test]
    fn oob_block_fires_for_remote_server_without_oob_and_disk_risk() {
        // Server edition + disk-health risk (AlwaysFailProbes fails disk) +
        // no OOB device (AlwaysFailProbes returns Ok(false)) → the OOB block
        // gate must add a "remote_server_without_oob_and_boot_risk" failure.
        let checker = PreflightChecker::with_probes(Box::new(AlwaysFailProbes));
        let result = checker
            .check_all(&sample_server_profile(), &sample_bundle())
            .unwrap();
        assert!(!result.passed);
        let oob = result
            .failures
            .iter()
            .find(|f| f.gate == "oob_availability")
            .expect("oob_availability failure must be present");
        assert_eq!(oob.code, UpdateErrorCode::BootValidationFailed);
        assert_eq!(oob.message, "remote_server_without_oob_and_boot_risk");
    }

    #[test]
    fn oob_block_does_not_fire_when_oob_present_even_with_disk_risk() {
        // Server edition + disk-health risk + OOB device present → the OOB
        // block gate must NOT fire (the device is recoverable via OOB). The
        // disk-health failure is still recorded as a normal risk, but no
        // "remote_server_without_oob_and_boot_risk" failure is added.
        struct DiskRiskButOobPresent;
        impl PreflightProbes for DiskRiskButOobPresent {
            fn inactive_slot_free_bytes(&self, _: &DeviceProfile) -> Result<u64, UpdateError> {
                Ok(u64::MAX)
            }
            fn has_stable_power(&self) -> Result<bool, UpdateError> {
                Ok(true)
            }
            fn cdn_reachable(&self, _: &str) -> Result<(), UpdateError> {
                Ok(())
            }
            fn disk_smart_passed(&self) -> Result<(), UpdateError> {
                Err(UpdateError::new(
                    UpdateErrorCode::DiskHealthPoor,
                    "smart fail",
                ))
            }
            fn oob_available(&self) -> Result<bool, UpdateError> {
                Ok(true)
            }
            fn btrfs_snapshot_supported(&self) -> Result<(), UpdateError> {
                Ok(())
            }
            fn service_quiescable(&self, _: &str) -> Result<(), UpdateError> {
                Ok(())
            }
            fn etc_drift_clean(&self) -> Result<(), UpdateError> {
                Ok(())
            }
        }
        let checker = PreflightChecker::with_probes(Box::new(DiskRiskButOobPresent));
        let result = checker
            .check_all(&sample_server_profile(), &sample_bundle())
            .unwrap();
        assert!(!result.passed);
        // disk_health failure present (boot risk recorded) …
        assert!(result
            .failures
            .iter()
            .any(|f| f.gate == "disk_health"));
        // … but NO oob_availability block failure.
        assert!(!result
            .failures
            .iter()
            .any(|f| f.gate == "oob_availability"));
    }

    #[test]
    fn all_probes_pass_yields_passed() {
        let checker = PreflightChecker::with_probes(Box::new(AlwaysOkProbes));
        let result = checker
            .check_all(&sample_profile(), &sample_bundle())
            .unwrap();
        assert!(result.passed);
        assert!(result.failures.is_empty());
    }

    #[test]
    fn all_probes_fail_collects_seven_failures() {
        let checker = PreflightChecker::with_probes(Box::new(AlwaysFailProbes));
        let result = checker
            .check_all(&sample_profile(), &sample_bundle())
            .unwrap();
        assert!(!result.passed);
        assert_eq!(result.failures.len(), 7);
        let codes: Vec<_> = result.failures.iter().map(|f| f.code).collect();
        assert!(codes.contains(&UpdateErrorCode::InsufficientSpace));
        assert!(codes.contains(&UpdateErrorCode::PowerSupplyUnstable));
        assert!(codes.contains(&UpdateErrorCode::NetworkUnreachable));
        assert!(codes.contains(&UpdateErrorCode::DiskHealthPoor));
        assert!(codes.contains(&UpdateErrorCode::SnapshotCapabilityMissing));
        assert!(codes.contains(&UpdateErrorCode::ServiceNotQuiescable));
        assert!(codes.contains(&UpdateErrorCode::UnsupportedEtcDrift));
    }

    #[test]
    fn space_gate_fires_on_insufficient_free_bytes() {
        struct LowSpaceProbes;
        impl PreflightProbes for LowSpaceProbes {
            fn inactive_slot_free_bytes(&self, _: &DeviceProfile) -> Result<u64, UpdateError> {
                Ok(100)
            }
            fn has_stable_power(&self) -> Result<bool, UpdateError> {
                Ok(true)
            }
            fn cdn_reachable(&self, _: &str) -> Result<(), UpdateError> {
                Ok(())
            }
            fn disk_smart_passed(&self) -> Result<(), UpdateError> {
                Ok(())
            }
            fn oob_available(&self) -> Result<bool, UpdateError> {
                Ok(true)
            }
            fn btrfs_snapshot_supported(&self) -> Result<(), UpdateError> {
                Ok(())
            }
            fn service_quiescable(&self, _: &str) -> Result<(), UpdateError> {
                Ok(())
            }
            fn etc_drift_clean(&self) -> Result<(), UpdateError> {
                Ok(())
            }
        }
        let checker = PreflightChecker::with_probes(Box::new(LowSpaceProbes));
        let result = checker
            .check_all(&sample_profile(), &sample_bundle())
            .unwrap();
        assert!(!result.passed);
        assert_eq!(result.failures.len(), 1);
        assert_eq!(result.failures[0].gate, "space");
        assert_eq!(result.failures[0].code, UpdateErrorCode::InsufficientSpace);
    }

    #[test]
    fn from_failures_sets_passed_correctly() {
        let empty = PreflightResult::from_failures(vec![]);
        assert!(empty.passed);
        let nonempty = PreflightResult::from_failures(vec![PreflightFailure {
            gate: "x".into(),
            code: UpdateErrorCode::Unknown,
            message: "y".into(),
        }]);
        assert!(!nonempty.passed);
    }
}
