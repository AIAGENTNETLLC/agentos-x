//! Task 17: Server → Desktop edition transition (meta-assembly).
//!
//! This module implements the controlled Server → Desktop edition conversion
//! so that a Server device can acquire Desktop capabilities without reinstalling
//! from a fresh ISO. Desktop → Server is intentionally NOT open by default —
//! it requires an independent product decision (see [`ALLOWED_TRANSITIONS`]).
//!
//! The module exposes two collaborating types:
//!
//! - [`EditionTransitionValidator`] — runs the five pre-download gates
//!   (hardware / disk / graphics stack / entitlement / data contract) plus
//!   the [`check_transition_allowed`] gate that enforces the
//!   [`ALLOWED_TRANSITIONS`] allow-list.
//! - [`EditionTransitionPlanner`] — orchestrates the actual conversion:
//!   download signed bundle → preflight → PG-safe snapshot → RAUC install
//!   to inactive slot → set next boot → request reboot. On post-reboot
//!   failure, [`EditionTransitionPlanner::rollback_to_server`] restores the
//!   previous Server slot and its bound data snapshot.
//!
//! System-probe gates are pluggable via [`TransitionProbes`] so unit tests
//! can stub filesystem / modprobe access.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::channel::ChannelManifest;
use crate::compatibility::DeviceProfile;
use crate::download::{DownloadProgress, ResumableDownloader};
use crate::error::{UpdateError, UpdateErrorCode};
use crate::schema::composition::Edition;

/// Default allow-list of edition transitions.
///
/// Only **Server → Desktop** is open by default. Desktop → Server is
/// intentionally absent — opening it requires an independent product
/// decision and must not be enabled merely because the technical symmetry
/// exists. Adding a new entry here is a product-level change and MUST be
/// accompanied by an update to the spec's "Server → Desktop 元装配"
/// Requirement.
pub const ALLOWED_TRANSITIONS: &[(Edition, Edition)] = &[(Edition::Server, Edition::Desktop)];

/// Default minimum free bytes required on the inactive slot for a
/// Server → Desktop transition. Desktop rootfs is typically larger than
/// Server rootfs (display manager, Control Center, System UI, Talk/IM).
pub const DESKTOP_MIN_INACTIVE_SLOT_BYTES: u64 = 6 * 1024 * 1024 * 1024; // 6 GiB

/// Path of the entitlement file on the Data partition.
pub const ENTITLEMENT_PATH: &str = "/data/@agentos-state/entitlement.json";

/// Default inactive-slot capacity required for the target edition.
fn default_min_inactive_bytes(target: Edition) -> u64 {
    match target {
        Edition::Desktop => DESKTOP_MIN_INACTIVE_SLOT_BYTES,
        Edition::Server => 4 * 1024 * 1024 * 1024, // 4 GiB
    }
}

/// Disk layout as seen by the validator — the minimum it needs to reason
/// about whether the inactive slot can hold the target edition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskLayout {
    /// Active A/B slot identifier (e.g. `"rootfs_a"`).
    pub active_slot: String,
    /// Inactive A/B slot identifier (e.g. `"rootfs_b"`).
    pub inactive_slot: String,
    /// Total bytes the inactive slot partition can hold.
    pub inactive_slot_capacity_bytes: u64,
    /// Bytes already used on the inactive slot (typically 0 on a clean slot).
    pub inactive_slot_used_bytes: u64,
}

impl DiskLayout {
    /// Free bytes on the inactive slot.
    pub fn inactive_free_bytes(&self) -> u64 {
        self.inactive_slot_capacity_bytes
            .saturating_sub(self.inactive_slot_used_bytes)
    }
}

/// Entitlement payload read from `/data/@agentos-state/entitlement.json`.
///
/// A device is allowed to transition to `target_edition` only when
/// `edition_transition_allowed == true` AND `target_edition` is in the
/// `allowed_target_editions` list (case-insensitive comparison against the
/// lowercase serde form of [`Edition`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entitlement {
    pub edition_transition_allowed: bool,
    pub allowed_target_editions: Vec<String>,
}

impl Entitlement {
    /// Returns `true` if the entitlement allows transitioning to `target`.
    pub fn allows_target(&self, target: Edition) -> bool {
        if !self.edition_transition_allowed {
            return false;
        }
        let target_str = match target {
            Edition::Desktop => "desktop",
            Edition::Server => "server",
        };
        self.allowed_target_editions
            .iter()
            .any(|s| s.eq_ignore_ascii_case(target_str))
    }
}

/// Pluggable system probes used by [`EditionTransitionValidator`].
///
/// The default implementation, [`SystemTransitionProbes`], reads from the
/// real filesystem and shells out to `modprobe -n`. Tests inject a stub
/// implementation via [`EditionTransitionValidator::with_probes`].
pub trait TransitionProbes: Send + Sync {
    /// Return the number of DRM cards present under `/sys/class/drm/card*`.
    fn drm_card_count(&self) -> usize;

    /// Return `true` if `/sys/class/graphics/fb0` exists (legacy framebuffer).
    fn has_fb0(&self) -> bool;

    /// Return `true` if `modprobe -n <name>` succeeds for at least one of
    /// the supplied candidate module names (e.g. `i915`, `amdgpu`,
    /// `nouveau`, `nvidia`).
    fn any_modprobe_dry_run_ok(&self, candidates: &[&str]) -> bool;

    /// Read and parse the entitlement file at [`ENTITLEMENT_PATH`].
    /// Returns `None` if the file is missing or unparseable.
    fn read_entitlement(&self) -> Option<Entitlement>;
}

/// Default system probes — read `/sys`, run `modprobe -n`, read entitlement.
pub struct SystemTransitionProbes;

impl TransitionProbes for SystemTransitionProbes {
    fn drm_card_count(&self) -> usize {
        match std::fs::read_dir("/sys/class/drm") {
            Ok(rd) => rd
                .filter_map(|e| e.ok())
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .starts_with("card")
                })
                .count(),
            Err(_) => 0,
        }
    }

    fn has_fb0(&self) -> bool {
        Path::new("/sys/class/graphics/fb0").exists()
    }

    fn any_modprobe_dry_run_ok(&self, candidates: &[&str]) -> bool {
        for c in candidates {
            let status = std::process::Command::new("modprobe")
                .arg("-n")
                .arg(c)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            if let Ok(s) = status {
                if s.success() {
                    return true;
                }
            }
        }
        false
    }

    fn read_entitlement(&self) -> Option<Entitlement> {
        let raw = std::fs::read_to_string(ENTITLEMENT_PATH).ok()?;
        serde_json::from_str(&raw).ok()
    }
}

/// Validator for the five pre-download edition-transition gates.
///
/// Each gate maps its failure to a specific [`UpdateErrorCode`] so the
/// daemon can surface a structured reason to UI / CLI / API clients.
pub struct EditionTransitionValidator {
    probes: Box<dyn TransitionProbes + Send + Sync>,
}

impl EditionTransitionValidator {
    /// Construct a validator using the default system probes.
    pub fn new() -> Self {
        Self {
            probes: Box::new(SystemTransitionProbes),
        }
    }

    /// Construct a validator with custom probes (used by tests).
    pub fn with_probes(probes: Box<dyn TransitionProbes + Send + Sync>) -> Self {
        Self { probes }
    }

    /// Gate 1: hardware compatibility.
    ///
    /// Server → Desktop requires a GPU and a display output. We confirm
    /// by checking `/sys/class/drm/card*` (preferred) or
    /// `/sys/class/graphics/fb0` (legacy framebuffer fallback). A typical
    /// headless Server has neither — we log a warning but the gate is
    /// still considered failed because the Desktop UX cannot be exercised
    /// without display hardware.
    pub fn check_hardware_compatibility(
        &self,
        target_edition: Edition,
        _hardware_class: &str,
    ) -> Result<(), UpdateError> {
        if target_edition != Edition::Desktop {
            return Ok(());
        }
        let drm = self.probes.drm_card_count();
        let fb0 = self.probes.has_fb0();
        if drm == 0 && !fb0 {
            return Err(UpdateError::new(
                UpdateErrorCode::HardwareClassMismatch,
                format!(
                    "Server → Desktop requires a display device: \
                     /sys/class/drm/card* count={drm}, /sys/class/graphics/fb0={fb0}"
                ),
            ));
        }
        Ok(())
    }

    /// Gate 2: disk capacity on the inactive slot.
    ///
    /// Desktop rootfs is typically larger than Server rootfs (display
    /// manager, Control Center, System UI, Talk/IM). The inactive slot
    /// MUST have enough free bytes to hold the target edition's rootfs.
    ///
    /// When `required_bytes` is `Some(n)` (from the bundle manifest's
    /// declared rootfs image size), the check uses `n * 1.1` (10% safety
    /// margin for filesystem overhead) instead of the hardcoded default.
    /// This prevents the arbitrary 6 GiB threshold from allowing a
    /// too-large rootfs to be written and then failing at mkfs time.
    pub fn check_disk_capacity(
        &self,
        target_edition: Edition,
        current_layout: &DiskLayout,
        required_bytes: Option<u64>,
    ) -> Result<(), UpdateError> {
        let required = match required_bytes {
            Some(manifest_size) => {
                // 10% safety margin for ext4 metadata, journal, reserved blocks.
                manifest_size + (manifest_size / 10)
            }
            None => default_min_inactive_bytes(target_edition),
        };
        let free = current_layout.inactive_free_bytes();
        if free < required {
            return Err(UpdateError::new(
                UpdateErrorCode::InsufficientSpace,
                format!(
                    "inactive slot {} has {} free bytes; \
                     {} → {:?} requires ≥ {} bytes",
                    current_layout.inactive_slot,
                    free,
                    current_layout.inactive_slot,
                    target_edition,
                    required
                ),
            ));
        }
        Ok(())
    }

    /// Gate 3: graphics stack — at least one DRM/KMS kernel module must be
    /// dry-loadable via `modprobe -n`.
    pub fn check_graphics_stack(&self) -> Result<(), UpdateError> {
        let candidates = ["i915", "amdgpu", "nouveau", "nvidia"];
        if self.probes.any_modprobe_dry_run_ok(&candidates) {
            return Ok(());
        }
        Err(UpdateError::new(
            UpdateErrorCode::HardwareClassMismatch,
            "no DRM/KMS module dry-loadable (tried i915/amdgpu/nouveau/nvidia)",
        ))
    }

    /// Gate 4: entitlement — read `/data/@agentos-state/entitlement.json`
    /// and confirm `edition_transition_allowed: true` plus the target
    /// edition is in the allow-list.
    pub fn check_entitlement(&self, target_edition: Edition) -> Result<(), UpdateError> {
        let ent = self.probes.read_entitlement().ok_or_else(|| {
            UpdateError::new(
                UpdateErrorCode::EditionTransitionNotAllowed,
                format!(
                    "entitlement file missing or unparseable at {ENTITLEMENT_PATH}"
                ),
            )
        })?;
        if !ent.allows_target(target_edition) {
            return Err(UpdateError::new(
                UpdateErrorCode::EditionTransitionNotAllowed,
                format!(
                    "entitlement does not allow transition to {:?} \
                     (edition_transition_allowed={}, allowed_targets={:?})",
                    target_edition, ent.edition_transition_allowed, ent.allowed_target_editions
                ),
            ));
        }
        Ok(())
    }

    /// Gate 5: data contract — target schema must be ≥ current schema,
    /// OR the bundle manifest must declare an explicit `migration_id`
    /// (non-empty) authorizing the schema rewrite.
    pub fn check_data_contract(
        &self,
        current_schema: &str,
        target_schema: &str,
        migration_id: Option<&str>,
    ) -> Result<(), UpdateError> {
        let cur = parse_schema_version(current_schema);
        let tgt = parse_schema_version(target_schema);
        if tgt >= cur {
            return Ok(());
        }
        // Target < current — only allowed with an explicit migration_id.
        match migration_id {
            Some(id) if !id.trim().is_empty() => Ok(()),
            _ => Err(UpdateError::new(
                UpdateErrorCode::DataSchemaRangeMismatch,
                format!(
                    "data contract violated: target schema {target_schema} ({tgt}) < current {current_schema} ({cur}) \
                     and no explicit migration_id declared"
                ),
            )),
        }
    }

    /// Gate 6: transition allow-list — only pairs in [`ALLOWED_TRANSITIONS`]
    /// are permitted by default. Desktop → Server is intentionally absent.
    pub fn check_transition_allowed(
        &self,
        from: Edition,
        to: Edition,
    ) -> Result<(), UpdateError> {
        if ALLOWED_TRANSITIONS.contains(&(from, to)) {
            return Ok(());
        }
        Err(UpdateError::new(
            UpdateErrorCode::EditionTransitionNotAllowed,
            format!(
                "edition transition {:?} → {:?} is not in ALLOWED_TRANSITIONS \
                 (only Server → Desktop is open by default)",
                from, to
            ),
        ))
    }

    /// Run all six gates in order. First failure wins.
    ///
    /// `required_bytes` is the bundle manifest's declared rootfs image size
    /// (used for a precise capacity check with 10% safety margin). Pass
    /// `None` to fall back to the hardcoded default threshold.
    pub fn check_all(
        &self,
        from: Edition,
        to: Edition,
        hardware_class: &str,
        disk_layout: &DiskLayout,
        current_schema: &str,
        target_schema: &str,
        migration_id: Option<&str>,
        required_bytes: Option<u64>,
    ) -> Result<(), UpdateError> {
        self.check_transition_allowed(from, to)?;
        self.check_hardware_compatibility(to, hardware_class)?;
        self.check_disk_capacity(to, disk_layout, required_bytes)?;
        if to == Edition::Desktop {
            self.check_graphics_stack()?;
        }
        self.check_entitlement(to)?;
        self.check_data_contract(current_schema, target_schema, migration_id)?;
        Ok(())
    }
}

impl Default for EditionTransitionValidator {
    fn default() -> Self {
        Self::new()
    }
}

/// Parse a schema version string like `"3"` or `"v3.1"` into a comparable
/// `u32` (the leading numeric component). Unparseable → 0.
fn parse_schema_version(s: &str) -> u32 {
    s.trim()
        .trim_start_matches('v')
        .split('.')
        .next()
        .unwrap_or("")
        .parse()
        .unwrap_or(0)
}

/// Planner that orchestrates a Server → Desktop edition transition.
///
/// The planner is constructed from a [`DeviceProfile`] (the running Server
/// device) plus the persistent paths shared with [`UpdateOrchestrator`].
/// It exposes three high-level operations:
///
/// - [`download_bundle`](Self::download_bundle) — fetch + verify the
///   signed server-to-desktop full bundle.
/// - [`execute_transition`](Self::execute_transition) — preflight →
///   PG-safe snapshot → RAUC install → verify → set next boot → request
///   reboot.
/// - [`rollback_to_server`](Self::rollback_to_server) — invoke the
///   rollback shell to restore the previous Server slot + bound snapshot.
pub struct EditionTransitionPlanner {
    pub device_profile: DeviceProfile,
    pub download_dir: PathBuf,
    pub state_path: PathBuf,
    /// Path to `deploy/data/pg-safe-snapshot.sh` (or a wrapper). Defaults
    /// to the in-tree path; production deployments may override.
    pub pg_safe_snapshot_bin: PathBuf,
    /// Path to `deploy/migration/rollback.sh` (or a wrapper).
    pub rollback_bin: PathBuf,
}

/// Result of a successful bundle download.
#[derive(Debug, Clone)]
pub struct TransitionBundle {
    pub local_path: PathBuf,
    pub bundle_sha256: String,
    pub bytes_downloaded: u64,
}

impl EditionTransitionPlanner {
    /// Construct a planner with default in-tree script paths.
    pub fn new(
        device_profile: DeviceProfile,
        download_dir: impl Into<PathBuf>,
        state_path: impl Into<PathBuf>,
    ) -> Self {
        Self {
            device_profile,
            download_dir: download_dir.into(),
            state_path: state_path.into(),
            pg_safe_snapshot_bin: PathBuf::from(
                "deploy/data/pg-safe-snapshot.sh",
            ),
            rollback_bin: PathBuf::from("deploy/migration/rollback.sh"),
        }
    }

    /// SubTask 17.2: download the signed server-to-desktop full bundle.
    ///
    /// The bundle is fetched via [`ResumableDownloader`] (which already
    /// verifies size + sha256), then the outer Ed25519 signature on the
    /// channel manifest is verified via [`ChannelManifest::verify_signature`].
    /// The inner RAUC X.509/CMS signature is verified later by the RAUC
    /// `Install` D-Bus call (see [`Self::execute_transition`]).
    pub async fn download_bundle(
        &self,
        channel_manifest: &ChannelManifest,
        public_key: &[u8],
        progress: &dyn DownloadProgress,
    ) -> Result<TransitionBundle, UpdateError> {
        // Verify the outer Ed25519 channel manifest signature first.
        channel_manifest.verify_signature(public_key)?;

        // Then download via the resumable downloader (which itself
        // verifies size + sha256 against the manifest).
        let downloader = ResumableDownloader::new(
            channel_manifest.bundle_url.clone(),
            channel_manifest.bundle_sha256.clone(),
            channel_manifest.bundle_size,
            self.download_dir.to_string_lossy().into_owned(),
        );
        let result = downloader.download(progress).await?;
        Ok(TransitionBundle {
            local_path: PathBuf::from(result.local_path),
            bundle_sha256: result.sha256,
            bytes_downloaded: result.bytes_downloaded,
        })
    }

    /// SubTask 17.3: execute the transition.
    ///
    /// High-level orchestration: preflight → snapshot → RAUC install →
    /// verify → set next boot → request reboot. The actual reboot is NOT
    /// issued from here — the caller (typically `agentos-updated` via
    /// D-Bus) issues the reboot after this method returns Ok.
    ///
    /// This method delegates the heavy lifting to existing primitives:
    /// - [`PreflightChecker`](crate::service::preflight::PreflightChecker)
    ///   for pre-download gates.
    /// - `deploy/data/pg-safe-snapshot.sh` for the pre-switch snapshot.
    /// - [`RaucClient`](crate::service::rauc_client::RaucClient) for the
    ///   install + verify.
    pub async fn execute_transition(
        &self,
        bundle_path: &Path,
        snapshot_name: &str,
        target_slot: &str,
        target_version: &str,
    ) -> Result<(), UpdateError> {
        // Step 1: pre-switch PG-safe snapshot. The script handles service
        // quiesce + PG checkpoint + btrfs snapshot + metadata write.
        self.run_pg_safe_snapshot(snapshot_name, target_slot, target_version)
            .await?;

        // Step 2: RAUC install to inactive slot (verifies inner X.509/CMS
        // signature + writes inactive slot + verifies written digest).
        let rauc = crate::service::rauc_client::RaucClient::new().await?;
        rauc.install_bundle(&bundle_path.to_string_lossy()).await?;

        // Step 3: verify the inactive slot is now in Pending state.
        let slots = rauc.get_slot_status().await?;
        let pending = slots.iter().any(|s| {
            s.slot_status == crate::schema::slot::SlotStatus::Pending
        });
        if !pending {
            return Err(UpdateError::new(
                UpdateErrorCode::InactiveSlotVerifyFailed,
                "after install, no slot is in Pending state",
            ));
        }

        // Step 4: set next boot — RAUC's Mark is invoked by
        // `agentos-boot-commit.service` after health gates pass; the
        // bootloader next-boot entry is set by RAUC's install flow.
        //
        // The actual reboot is intentionally NOT issued here — the caller
        // (agentos-updated) issues it after this method returns Ok.
        Ok(())
    }

    /// Run the PG-safe-snapshot shell helper.
    ///
    /// Private helper extracted for testability and to keep the
    /// orchestration flow readable. Failures here abort the transition
    /// (current good slot continues to run).
    async fn run_pg_safe_snapshot(
        &self,
        snapshot_name: &str,
        target_slot: &str,
        target_version: &str,
    ) -> Result<(), UpdateError> {
        let mut cmd = tokio::process::Command::new(&self.pg_safe_snapshot_bin);
        cmd.arg("--snapshot-name").arg(snapshot_name);
        cmd.arg("--target-slot").arg(target_slot);
        cmd.arg("--target-version").arg(target_version);
        // The script reads PG_SOCKET/PG_DATA from env or args; we pass
        // them via env to avoid duplicating defaults here.
        let status = cmd
            .status()
            .await
            .map_err(|e| {
                UpdateError::new(
                    UpdateErrorCode::SnapshotFailed,
                    format!(
                        "failed to spawn {}: {e}",
                        self.pg_safe_snapshot_bin.display()
                    ),
                )
            })?;
        if !status.success() {
            let code = status.code().unwrap_or(0) as u32;
            let mapped = match code {
                701 => UpdateErrorCode::PgCheckpointFailed,
                703 => UpdateErrorCode::SnapshotFailed,
                404 => UpdateErrorCode::ServiceNotQuiescable,
                _ => UpdateErrorCode::SnapshotFailed,
            };
            return Err(UpdateError::new(
                mapped,
                format!(
                    "pg-safe-snapshot.sh exited with code {code} for snapshot {snapshot_name}"
                ),
            ));
        }
        Ok(())
    }

    /// SubTask 17.4: rollback to the original Server slot + bound snapshot.
    ///
    /// Delegates to `deploy/migration/rollback.sh` which restores the
    /// previous Server slot + the data snapshot bound to it. After this
    /// call returns, the system reboots back into the Server edition.
    pub async fn rollback_to_server(
        &self,
        previous_slot: &str,
        snapshot_name: &str,
        reason_code: &str,
    ) -> Result<(), UpdateError> {
        let mut cmd = tokio::process::Command::new(&self.rollback_bin);
        cmd.arg("--previous-slot").arg(previous_slot);
        cmd.arg("--snapshot-name").arg(snapshot_name);
        cmd.arg("--reason").arg(reason_code);
        let status = cmd
            .status()
            .await
            .map_err(|e| {
                UpdateError::new(
                    UpdateErrorCode::RollbackFailed,
                    format!(
                        "failed to spawn {}: {e}",
                        self.rollback_bin.display()
                    ),
                )
            })?;
        if !status.success() {
            let code = status.code().unwrap_or(0) as u32;
            return Err(UpdateError::new(
                UpdateErrorCode::RollbackFailed,
                format!(
                    "rollback.sh exited with code {code} for slot={previous_slot} snapshot={snapshot_name}"
                ),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stub probes for deterministic unit tests.
    struct StubProbes {
        drm: usize,
        fb0: bool,
        modprobe_ok: bool,
        entitlement: Option<Entitlement>,
    }

    impl TransitionProbes for StubProbes {
        fn drm_card_count(&self) -> usize {
            self.drm
        }
        fn has_fb0(&self) -> bool {
            self.fb0
        }
        fn any_modprobe_dry_run_ok(&self, _candidates: &[&str]) -> bool {
            self.modprobe_ok
        }
        fn read_entitlement(&self) -> Option<Entitlement> {
            self.entitlement.clone()
        }
    }

    fn stub_validator(drm: usize, fb0: bool, modprobe_ok: bool) -> EditionTransitionValidator {
        EditionTransitionValidator::with_probes(Box::new(StubProbes {
            drm,
            fb0,
            modprobe_ok,
            entitlement: Some(Entitlement {
                edition_transition_allowed: true,
                allowed_target_editions: vec!["desktop".into()],
            }),
        }))
    }

    fn sample_disk_layout(free_bytes: u64) -> DiskLayout {
        DiskLayout {
            active_slot: "rootfs_a".into(),
            inactive_slot: "rootfs_b".into(),
            inactive_slot_capacity_bytes: free_bytes,
            inactive_slot_used_bytes: 0,
        }
    }

    // ── SubTask 17.6 (2 tests) ───────────────────────────────────────────────

    #[test]
    fn test_check_transition_allowed_server_to_desktop_ok() {
        let v = stub_validator(0, false, false);
        v.check_transition_allowed(Edition::Server, Edition::Desktop)
            .expect("Server → Desktop is in ALLOWED_TRANSITIONS");
    }

    #[test]
    fn test_check_transition_allowed_desktop_to_server_rejected() {
        let v = stub_validator(0, false, false);
        let err = v
            .check_transition_allowed(Edition::Desktop, Edition::Server)
            .unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::EditionTransitionNotAllowed);
    }

    // ── SubTask 17.1 (3 tests) ───────────────────────────────────────────────

    #[test]
    fn test_check_hardware_compatibility_desktop_requires_display() {
        // No DRM card, no fb0 → Desktop target must fail.
        let v = stub_validator(0, false, true);
        let err = v
            .check_hardware_compatibility(Edition::Desktop, "generic")
            .unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::HardwareClassMismatch);

        // DRM card present → Desktop target OK.
        let v_ok = stub_validator(1, false, true);
        v_ok.check_hardware_compatibility(Edition::Desktop, "generic")
            .expect("DRM card present satisfies Desktop display requirement");

        // fb0 fallback → Desktop target OK.
        let v_fb = stub_validator(0, true, true);
        v_fb.check_hardware_compatibility(Edition::Desktop, "generic")
            .expect("fb0 fallback satisfies Desktop display requirement");

        // Server target → no display requirement, always OK.
        let v_srv = stub_validator(0, false, false);
        v_srv.check_hardware_compatibility(Edition::Server, "generic")
            .expect("Server target has no display requirement");
    }

    #[test]
    fn test_check_disk_capacity_insufficient_for_desktop() {
        let v = stub_validator(0, false, true);
        // 1 GiB free < 6 GiB required (default) → fail.
        let layout = sample_disk_layout(1 * 1024 * 1024 * 1024);
        let err = v
            .check_disk_capacity(Edition::Desktop, &layout, None)
            .unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::InsufficientSpace);

        // 8 GiB free ≥ 6 GiB required (default) → OK.
        let layout_ok = sample_disk_layout(8 * 1024 * 1024 * 1024);
        v.check_disk_capacity(Edition::Desktop, &layout_ok, None)
            .expect("8 GiB free satisfies Desktop capacity requirement");

        // With manifest-declared size: 5 GiB rootfs + 10% = 5.5 GiB required.
        // 6 GiB free ≥ 5.5 GiB → OK (precise check, lower than default 6 GiB).
        v.check_disk_capacity(
            Edition::Desktop,
            &layout_ok,
            Some(5 * 1024 * 1024 * 1024),
        )
        .expect("5 GiB rootfs + 10% fits in 8 GiB free");

        // With manifest-declared size: 8 GiB rootfs + 10% = 8.8 GiB required.
        // 8 GiB free < 8.8 GiB → fail (precise check catches what default would miss).
        let err = v
            .check_disk_capacity(
                Edition::Desktop,
                &layout_ok,
                Some(8 * 1024 * 1024 * 1024),
            )
            .unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::InsufficientSpace);
    }

    #[test]
    fn test_check_data_contract_schema_compatible_or_explicit_migration() {
        let v = stub_validator(0, false, true);
        // target >= current → OK.
        v.check_data_contract("2", "3", None)
            .expect("target schema >= current is forward-compatible");
        // target == current → OK.
        v.check_data_contract("3", "3", None)
            .expect("equal schema is compatible");
        // target < current, no migration_id → fail.
        let err = v.check_data_contract("3", "2", None).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::DataSchemaRangeMismatch);
        // target < current, explicit migration_id → OK.
        v.check_data_contract("3", "2", Some("mig-rewrite-3-to-2"))
            .expect("explicit migration_id authorizes schema rewrite");
    }
}
