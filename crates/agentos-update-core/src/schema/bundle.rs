//! RAUC bundle manifest — AgentOS extensions.
//!
//! [`BundleManifest`] extends the standard RAUC bundle manifest with
//! AgentOS-specific fields: composition lock, data-schema migration range,
//! health contract, edition/arch/hardware-class compatibility, and channel
//! capability.

use serde::{Deserialize, Serialize};

use crate::schema::composition::{Arch, CompositionLock, Edition};
use crate::schema::health_contract::HealthContract;

/// Channel capability of the target device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelCapability {
    /// Full A/B slot update (atomic, rollback-capable).
    Ab,
    /// Legacy tar-based update (no A/B, no atomic rollback).
    LegacyTar,
}

/// AgentOS-extended RAUC bundle manifest.
///
/// This structure is embedded inside (or referenced by) the RAUC bundle's
/// manifest section. It carries all the metadata the update daemon needs to
/// decide whether a bundle is compatible with the running system and how to
/// install it safely.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleManifest {
    /// Embedded composition lock — pins every build artifact.
    pub composition: CompositionLock,
    /// Source data schema version (what the running system has).
    pub data_schema_from: u32,
    /// Target data schema version (what the bundle expects).
    pub data_schema_to: u32,
    /// Migration identifier for the data-schema migration.
    pub migration_id: String,
    /// Whether the update is safe to roll back.
    pub rollback_safe: bool,
    /// Minimum free bytes required on the inactive slot.
    pub min_free_bytes: u64,
    /// Services that must be quiesced (stopped) during the update.
    pub requires_service_quiesce: Vec<String>,
    /// Estimated duration of the update in seconds (for UI progress display).
    pub estimated_duration_secs: u32,
    /// Embedded health contract (gates + base-security baseline).
    pub health_contract: HealthContract,
    /// Edition this bundle targets.
    pub edition: Edition,
    /// Architecture this bundle targets.
    pub arch: Arch,
    /// Hardware class this bundle targets.
    pub hardware_class: String,
    /// Channel capability required (A/B vs legacy tar).
    pub channel_capability: ChannelCapability,
    /// Source edition — present only for edition-transition bundles.
    pub edition_from: Option<Edition>,
    /// Target edition — present only for edition-transition bundles.
    pub edition_to: Option<Edition>,
    /// Whether this is an edition-transition bundle (e.g. desktop → server).
    pub transition: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::health_contract::*;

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

    #[test]
    fn channel_capability_serde() {
        assert_eq!(
            serde_json::to_string(&ChannelCapability::Ab).unwrap(),
            r#""ab""#
        );
        assert_eq!(
            serde_json::to_string(&ChannelCapability::LegacyTar).unwrap(),
            r#""legacy_tar""#
        );
    }

    #[test]
    fn bundle_manifest_roundtrip() {
        let manifest = BundleManifest {
            composition: sample_composition(),
            data_schema_from: 2,
            data_schema_to: 3,
            migration_id: "mig-002-003".into(),
            rollback_safe: true,
            min_free_bytes: 1_073_741_824,
            requires_service_quiesce: vec!["postgresql".into(), "agentx-api".into()],
            estimated_duration_secs: 300,
            health_contract: sample_health_contract(),
            edition: Edition::Desktop,
            arch: Arch::Amd64,
            hardware_class: "generic".into(),
            channel_capability: ChannelCapability::Ab,
            edition_from: None,
            edition_to: None,
            transition: false,
        };
        let json = serde_json::to_string(&manifest).unwrap();
        let back: BundleManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(back.data_schema_from, 2);
        assert_eq!(back.data_schema_to, 3);
        assert!(back.rollback_safe);
        assert_eq!(back.requires_service_quiesce.len(), 2);
        assert_eq!(back.channel_capability, ChannelCapability::Ab);
        assert!(!back.transition);
        assert!(back.edition_from.is_none());
    }

    #[test]
    fn edition_transition_bundle() {
        let manifest = BundleManifest {
            composition: sample_composition(),
            data_schema_from: 2,
            data_schema_to: 3,
            migration_id: "mig-desktop-to-server".into(),
            rollback_safe: false,
            min_free_bytes: 2_000_000_000,
            requires_service_quiesce: vec![],
            estimated_duration_secs: 600,
            health_contract: sample_health_contract(),
            edition: Edition::Server,
            arch: Arch::Arm64,
            hardware_class: "rpi5".into(),
            channel_capability: ChannelCapability::Ab,
            edition_from: Some(Edition::Desktop),
            edition_to: Some(Edition::Server),
            transition: true,
        };
        let json = serde_json::to_string(&manifest).unwrap();
        assert!(json.contains(r#""edition_from":"desktop""#));
        assert!(json.contains(r#""edition_to":"server""#));
        assert!(json.contains(r#""transition":true"#));
        let back: BundleManifest = serde_json::from_str(&json).unwrap();
        assert!(back.transition);
        assert_eq!(back.edition_from, Some(Edition::Desktop));
        assert_eq!(back.edition_to, Some(Edition::Server));
    }
}
