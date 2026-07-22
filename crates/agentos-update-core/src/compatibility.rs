//! Device-side compatibility matching for OTA bundle manifests.
//!
//! [`DeviceProfile`] holds the running device's immutable identity (edition,
//! arch, hardware class, bootloader version, data schema version, OTA version,
//! A/B slot status). It is the device-side input to the compatibility check
//! that runs before any bundle is downloaded or installed.
//!
//! [`DeviceProfile::check_compatibility`] validates a [`BundleManifest`]
//! against the device profile, checking (in order):
//! 1. Edition match
//! 2. Architecture match
//! 3. Hardware class match
//! 4. Bootloader version sufficiency (bundle's required kernel/bootchain
//!    version ≤ device's current bootloader version)
//! 5. Data schema range containment
//! 6. Edition-transition validity (if `manifest.transition`)

use crate::error::{UpdateError, UpdateErrorCode};
use crate::schema::bundle::BundleManifest;
use crate::schema::composition::{Arch, Edition};

/// Device-side profile — the running system's immutable identity and slot state.
///
/// Constructed at boot from the device's hardware identity, bootloader
/// version, current data schema, installed OTA version, and A/B slot metadata.
#[derive(Debug, Clone)]
pub struct DeviceProfile {
    pub edition: Edition,
    pub arch: Arch,
    pub hardware_class: String,
    /// Current bootloader version (semver-style, e.g. `"1.2.0"`).
    pub current_bootloader_version: String,
    /// Current data schema version the running system uses.
    pub current_data_schema: u32,
    /// Current installed OTA version (monotonic counter).
    pub current_ota_ver: u32,
    pub slot_status: SlotStatus,
}

/// A/B slot status — which slot is active/inactive and what versions they hold.
///
/// This is a device-profile-level view (string slot identifiers + versions),
/// distinct from [`crate::schema::slot::SlotStatus`] (the per-slot lifecycle
/// enum: Good / Pending / Bad).
#[derive(Debug, Clone)]
pub struct SlotStatus {
    pub active_slot: String,
    pub inactive_slot: String,
    pub active_version: String,
    pub inactive_version: Option<String>,
}

impl DeviceProfile {
    /// Check whether a bundle manifest is compatible with this device.
    ///
    /// Checks (in order, first failure wins):
    /// - **Edition**: `manifest.edition == self.edition`
    /// - **Arch**: `manifest.arch == self.arch`
    /// - **Hardware class**: `manifest.hardware_class == self.hardware_class`
    /// - **Bootloader**: `manifest.composition.kernel` (used as the required
    ///   minimum bootchain version) must be ≤ `self.current_bootloader_version`
    ///   in semver order. If the bundle requires a higher version, returns
    ///   [`BootloaderVersionTooLow`](UpdateErrorCode::BootloaderVersionTooLow).
    /// - **Data schema range**: `self.current_data_schema` must be within
    ///   `[manifest.data_schema_from, manifest.data_schema_to]`.
    /// - **Edition transition**: if `manifest.transition` is true,
    ///   `manifest.edition_from` must equal `Some(self.edition)`,
    ///   `manifest.edition_to` must be `Some`, and the `(from, to)` pair
    ///   must be in
    ///   [`ALLOWED_TRANSITIONS`](crate::edition_transition::ALLOWED_TRANSITIONS).
    ///   Only Server → Desktop is open by default.
    pub fn check_compatibility(&self, manifest: &BundleManifest) -> Result<(), UpdateError> {
        // 1. Edition (skip strict match for transition bundles — the target
        //    edition differs from the device's current edition by design;
        //    transition validity is checked in step 6 instead).
        if !manifest.transition && manifest.edition != self.edition {
            return Err(UpdateError::new(
                UpdateErrorCode::EditionMismatch,
                format!(
                    "edition mismatch: device={:?} bundle={:?}",
                    self.edition, manifest.edition
                ),
            ));
        }

        // 2. Architecture
        if manifest.arch != self.arch {
            return Err(UpdateError::new(
                UpdateErrorCode::ArchMismatch,
                format!(
                    "arch mismatch: device={:?} bundle={:?}",
                    self.arch, manifest.arch
                ),
            ));
        }

        // 3. Hardware class
        if manifest.hardware_class != self.hardware_class {
            return Err(UpdateError::new(
                UpdateErrorCode::HardwareClassMismatch,
                format!(
                    "hardware_class mismatch: device={} bundle={}",
                    self.hardware_class, manifest.hardware_class
                ),
            ));
        }

        // 4. Bootloader version: the bundle's composition.kernel represents the
        //    minimum bootchain version required. If it is strictly greater than
        //    the device's current bootloader version, the bootloader is too low.
        if version_gt(&manifest.composition.kernel, &self.current_bootloader_version) {
            return Err(UpdateError::new(
                UpdateErrorCode::BootloaderVersionTooLow,
                format!(
                    "bootloader too low: device={}, bundle requires (kernel/bootchain) {}",
                    self.current_bootloader_version, manifest.composition.kernel
                ),
            ));
        }

        // 5. Data schema range
        if self.current_data_schema < manifest.data_schema_from
            || self.current_data_schema > manifest.data_schema_to
        {
            return Err(UpdateError::new(
                UpdateErrorCode::DataSchemaRangeMismatch,
                format!(
                    "data schema {} not in bundle range [{}, {}]",
                    self.current_data_schema,
                    manifest.data_schema_from,
                    manifest.data_schema_to
                ),
            ));
        }

        // 6. Edition transition validity
        if manifest.transition {
            if manifest.edition_from != Some(self.edition) {
                return Err(UpdateError::new(
                    UpdateErrorCode::EditionMismatch,
                    format!(
                        "transition bundle edition_from {:?} does not match device edition {:?}",
                        manifest.edition_from, self.edition
                    ),
                ));
            }
            let Some(target) = manifest.edition_to else {
                return Err(UpdateError::new(
                    UpdateErrorCode::EditionMismatch,
                    "transition bundle has transition=true but edition_to is None",
                ));
            };
            // SubTask 17.5/17.6: the (from, to) pair MUST be in the
            // ALLOWED_TRANSITIONS allow-list. Only Server → Desktop is
            // open by default; Desktop → Server requires an independent
            // product decision (do not enable by technical symmetry).
            if !crate::edition_transition::ALLOWED_TRANSITIONS.contains(&(self.edition, target)) {
                return Err(UpdateError::new(
                    UpdateErrorCode::EditionTransitionNotAllowed,
                    format!(
                        "edition transition {:?} → {:?} is not in ALLOWED_TRANSITIONS \
                         (only Server → Desktop is open by default)",
                        self.edition, target
                    ),
                ));
            }
        }

        Ok(())
    }

    /// Reject downgrade: `target_ota_ver` must be ≥ `self.current_ota_ver`.
    ///
    /// Returns [`DowngradeRejected`](UpdateErrorCode::DowngradeRejected) if the
    /// target OTA version is lower than the current installed version.
    pub fn check_downgrade(&self, target_ota_ver: u32) -> Result<(), UpdateError> {
        if target_ota_ver < self.current_ota_ver {
            return Err(UpdateError::new(
                UpdateErrorCode::DowngradeRejected,
                format!(
                    "target ota_ver {} < current {} (downgrade rejected)",
                    target_ota_ver, self.current_ota_ver
                ),
            ));
        }
        Ok(())
    }
}

/// Parse a dot-separated version string into a `Vec<u32>` (strips a leading
/// `v`). Non-numeric segments cause the version to sort as `[0]`.
fn parse_semver(v: &str) -> Vec<u32> {
    let trimmed = v.trim().trim_start_matches('v');
    if trimmed.is_empty() {
        return vec![0];
    }
    trimmed
        .split('.')
        .map(|p| p.parse::<u32>().unwrap_or(0))
        .collect()
}

/// Return `true` if semver `a` is strictly greater than `b` (missing segments
/// treated as 0).
fn version_gt(a: &str, b: &str) -> bool {
    let va = parse_semver(a);
    let vb = parse_semver(b);
    let len = va.len().max(vb.len());
    for i in 0..len {
        let av = va.get(i).copied().unwrap_or(0);
        let bv = vb.get(i).copied().unwrap_or(0);
        match av.cmp(&bv) {
            std::cmp::Ordering::Greater => return true,
            std::cmp::Ordering::Less => return false,
            std::cmp::Ordering::Equal => continue,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::bundle::ChannelCapability;
    use crate::schema::composition::CompositionLock;
    use crate::schema::health_contract::*;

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
            migration_id: "mig-002-003".into(),
            rollback_safe: true,
            min_free_bytes: 1_073_741_824,
            requires_service_quiesce: vec![],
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

    #[test]
    fn test_all_compatible() {
        let profile = sample_profile();
        let bundle = sample_bundle();
        profile
            .check_compatibility(&bundle)
            .expect("matching profile and bundle should pass all checks");
    }

    #[test]
    fn test_edition_mismatch() {
        let profile = sample_profile();
        let mut bundle = sample_bundle();
        bundle.edition = Edition::Server;
        bundle.composition.edition = Edition::Server;
        let err = profile.check_compatibility(&bundle).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::EditionMismatch);
    }

    #[test]
    fn test_arch_mismatch() {
        let profile = sample_profile();
        let mut bundle = sample_bundle();
        bundle.arch = Arch::Arm64;
        bundle.composition.arch = Arch::Arm64;
        let err = profile.check_compatibility(&bundle).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::ArchMismatch);
    }

    #[test]
    fn test_hardware_class_mismatch() {
        let profile = sample_profile();
        let mut bundle = sample_bundle();
        bundle.hardware_class = "rpi5".into();
        let err = profile.check_compatibility(&bundle).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::HardwareClassMismatch);
    }

    #[test]
    fn test_bootloader_version_too_low() {
        let profile = sample_profile(); // current_bootloader_version = "6.1.0"
        let mut bundle = sample_bundle();
        // Bundle requires kernel "6.2.0" > device's "6.1.0" → too low.
        bundle.composition.kernel = "6.2.0".into();
        let err = profile.check_compatibility(&bundle).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::BootloaderVersionTooLow);

        // Equal version → OK (not strictly greater).
        bundle.composition.kernel = "6.1.0".into();
        profile
            .check_compatibility(&bundle)
            .expect("equal bootloader version should pass");

        // Lower version → OK.
        bundle.composition.kernel = "5.15.0".into();
        profile
            .check_compatibility(&bundle)
            .expect("lower kernel version should pass");
    }

    #[test]
    fn test_schema_range_mismatch() {
        let profile = sample_profile(); // current_data_schema = 2
        let mut bundle = sample_bundle(); // data_schema_from=2, data_schema_to=3

        // current=2 is in [2,3] → OK (already tested in test_all_compatible).

        // current=1 < from=2 → mismatch.
        bundle.data_schema_from = 3;
        bundle.data_schema_to = 4;
        let err = profile.check_compatibility(&bundle).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::DataSchemaRangeMismatch);

        // current=2, range [0,1] → mismatch (2 > 1).
        bundle.data_schema_from = 0;
        bundle.data_schema_to = 1;
        let err = profile.check_compatibility(&bundle).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::DataSchemaRangeMismatch);
    }

    #[test]
    fn test_edition_transition_valid() {
        // Server → Desktop is the only allowed transition by default.
        let mut profile = sample_profile(); // edition = Desktop
        profile.edition = Edition::Server;
        let mut bundle = sample_bundle();
        bundle.transition = true;
        bundle.edition_from = Some(Edition::Server);
        bundle.edition_to = Some(Edition::Desktop);
        bundle.edition = Edition::Desktop;
        bundle.composition.edition = Edition::Desktop;
        // Device edition is Server, which matches edition_from → OK.
        profile
            .check_compatibility(&bundle)
            .expect("valid Server → Desktop transition should pass");
    }

    #[test]
    fn test_edition_transition_invalid_from() {
        let mut profile = sample_profile(); // edition = Desktop
        profile.edition = Edition::Server;
        let mut bundle = sample_bundle();
        bundle.transition = true;
        // edition_from doesn't match device edition.
        bundle.edition_from = Some(Edition::Desktop);
        bundle.edition_to = Some(Edition::Server);
        let err = profile.check_compatibility(&bundle).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::EditionMismatch);
    }

    #[test]
    fn test_edition_transition_missing_to() {
        let mut profile = sample_profile();
        profile.edition = Edition::Server;
        let mut bundle = sample_bundle();
        bundle.transition = true;
        bundle.edition_from = Some(Edition::Server);
        bundle.edition_to = None;
        let err = profile.check_compatibility(&bundle).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::EditionMismatch);
    }

    #[test]
    fn test_edition_transition_not_allowed_desktop_to_server() {
        // Desktop → Server is NOT in ALLOWED_TRANSITIONS → must be rejected
        // with EditionTransitionNotAllowed (SubTask 17.5/17.6).
        let profile = sample_profile(); // edition = Desktop
        let mut bundle = sample_bundle();
        bundle.transition = true;
        bundle.edition_from = Some(Edition::Desktop);
        bundle.edition_to = Some(Edition::Server);
        bundle.edition = Edition::Server;
        bundle.composition.edition = Edition::Server;
        let err = profile.check_compatibility(&bundle).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::EditionTransitionNotAllowed);
    }

    #[test]
    fn test_check_downgrade_rejected() {
        let profile = sample_profile(); // current_ota_ver = 40
        // Lower target → downgrade.
        let err = profile.check_downgrade(39).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::DowngradeRejected);
        // Equal target → allowed.
        profile.check_downgrade(40).expect("equal version is not a downgrade");
        // Higher target → upgrade, allowed.
        profile.check_downgrade(41).expect("higher version is an upgrade");
    }

    #[test]
    fn test_version_gt_semantics() {
        assert!(version_gt("2.0.0", "1.0.0"));
        assert!(version_gt("1.2.0", "1.1.0"));
        assert!(version_gt("1.0.1", "1.0.0"));
        assert!(!version_gt("1.0.0", "1.0.0"));
        assert!(!version_gt("1.0.0", "2.0.0"));
        // Missing segments treated as 0.
        assert!(version_gt("1.1", "1.0.0"));
        assert!(!version_gt("1.0", "1.0.1"));
        // v-prefix stripped.
        assert!(!version_gt("v1.0.0", "1.0.0"));
    }
}
