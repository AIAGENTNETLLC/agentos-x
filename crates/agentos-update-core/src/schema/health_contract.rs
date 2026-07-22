//! `health-contract.json` schema — base-security baseline + health gates.
//!
//! The health contract is embedded inside the bundle manifest and defines two
//! things:
//!
//! 1. **Base security baseline** ([`BaseSecurityBaseline`]) — seven invariant
//!    contracts that must hold for the update to be considered safe.  These
//!    are declarative booleans; the update daemon verifies each one at
//!    preflight and post-reboot.
//!
//! 2. **Health gates** ([`HealthGateSpec`]) — a list of named health checks,
//!    each scoped to a [`HealthLayer`], that must pass before the update is
//!    committed.

use serde::{Deserialize, Serialize};

// ─── top-level ─────────────────────────────────────────────────────────────

/// Top-level health contract embedded in `health-contract.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthContract {
    pub base_security: BaseSecurityBaseline,
    pub health_gates: Vec<HealthGateSpec>,
}

// ─── base security: seven invariant contracts ──────────────────────────────

/// Aggregate of the seven base-security invariant contracts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseSecurityBaseline {
    pub signing_trust: SigningTrustContract,
    pub identity_key_isolation: KeyIsolationContract,
    pub secure_boot: SecureBootContract,
    pub anti_downgrade: AntiDowngradeContract,
    pub firmware_safety: FirmwareSafetyContract,
    pub diagnostics_desensitization: DesensitizationContract,
    pub least_privilege: LeastPrivilegeContract,
}

/// Signing & trust-store invariants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigningTrustContract {
    /// Channel manifest must be signed with Ed25519.
    pub ed25519_channel_required: bool,
    /// RAUC bundle must be signed with X.509 CMS.
    pub rauc_x509_cms_required: bool,
    /// Channel trust store is independent from bundle trust store.
    pub independent_trust_store: bool,
    /// Documented key rotation practice exists.
    pub key_rotation_practice: bool,
}

/// Identity-key isolation invariants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyIsolationContract {
    /// `/secrets` subvolume is isolated from system slots.
    pub secrets_subvolume_isolated: bool,
    /// System (A/B) slots contain no device-specific keys.
    pub system_slot_no_device_keys: bool,
    /// `agentos-updated` is reachable via D-Bus only (no other surface).
    pub agentos_updated_dbus_only: bool,
    /// UI process runs as non-root.
    pub ui_no_root: bool,
    /// CLI talks to the daemon via D-Bus, not direct privileged calls.
    pub cli_via_dbus: bool,
}

/// UEFI Secure Boot & boot-chain locking invariants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecureBootContract {
    /// UEFI Secure Boot remains enabled through the update.
    pub uefi_secure_boot_retained: bool,
    /// Bootloader, kernel, and initramfs are locked (no unsigned chain links).
    pub bootloader_kernel_initramfs_locked: bool,
    /// Release manifest is signed.
    pub release_manifest_signed: bool,
}

/// Anti-downgrade invariants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AntiDowngradeContract {
    /// Downgrade is rejected by default.
    pub downgrade_default_reject: bool,
    /// Rollback authorization is only possible from recovery.
    pub recovery_only_rollback_authorization: bool,
}

/// Firmware safety invariants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirmwareSafetyContract {
    /// Single-bank firmware with split commit gate (no in-place A/B firmware).
    pub single_bank_split_commit_gate: bool,
    /// Software A/B must not override hardware-risk firmware updates.
    pub no_software_ab_override_hardware_risk: bool,
}

/// Diagnostics desensitization invariants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesensitizationContract {
    /// Diagnostics contain no private keys.
    pub no_private_keys: bool,
    /// Diagnostics contain no tokens.
    pub no_tokens: bool,
    /// Diagnostics contain no email content.
    pub no_email_content: bool,
    /// Diagnostics contain no user documents.
    pub no_user_docs: bool,
}

/// Least-privilege invariants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeastPrivilegeContract {
    /// `agentos-updated` is the sole root-level update service.
    pub agentos_updated_sole_root_update_service: bool,
    /// UI never uses `sudo` / `pkexec`.
    pub ui_no_sudo_pkexec: bool,
    /// CLI runs via D-Bus, not as root.
    pub cli_dbus_not_root: bool,
}

// ─── health gates ──────────────────────────────────────────────────────────

/// A single health-gate specification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthGateSpec {
    /// Human-readable gate name (e.g. `"postgres-ready"`).
    pub gate_name: String,
    /// The layer this gate belongs to.
    pub layer: HealthLayer,
    /// Whether the gate is required (vs. best-effort).
    pub required: bool,
}

/// Logical layer a health gate belongs to.
///
/// Layers span the full stack from boot firmware to desktop/server
/// application surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthLayer {
    // ── low-level boot chain ──────────────────────────────────────────
    Boot,
    Kernel,
    Driver,
    Firmware,
    /// Combined driver + firmware gate (SubTask 3.2). Used by
    /// `DriverFirmwareGate` which checks both required kernel modules and
    /// firmware versions in a single gate. The separate `Driver` and
    /// `Firmware` variants remain for fine-grained per-layer specs.
    DriverFirmware,
    Rootfs,
    Systemd,
    Data,
    AgentX,
    Security,
    Update,

    // ── desktop surfaces ──────────────────────────────────────────────
    DesktopDisplay,
    DesktopControlCenter,
    DesktopSystemUi,
    DesktopTalkIm,

    // ── server surfaces ───────────────────────────────────────────────
    ServerNetwork,
    ServerPostgres,
    ServerAgentxApi,
    ServerAudit,
    ServerRemoteMgmt,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_layer_serde() {
        assert_eq!(
            serde_json::to_string(&HealthLayer::DesktopControlCenter).unwrap(),
            r#""desktop_control_center""#
        );
        assert_eq!(
            serde_json::to_string(&HealthLayer::ServerPostgres).unwrap(),
            r#""server_postgres""#
        );
        let l: HealthLayer = serde_json::from_str(r#""boot""#).unwrap();
        assert_eq!(l, HealthLayer::Boot);
    }

    #[test]
    fn base_security_all_true() {
        let bs = BaseSecurityBaseline {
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
        };
        let json = serde_json::to_string(&bs).unwrap();
        let back: BaseSecurityBaseline = serde_json::from_str(&json).unwrap();
        assert!(back.signing_trust.ed25519_channel_required);
        assert!(back.identity_key_isolation.cli_via_dbus);
        assert!(back.firmware_safety.single_bank_split_commit_gate);
    }

    #[test]
    fn health_contract_roundtrip() {
        let hc = HealthContract {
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
            health_gates: vec![
                HealthGateSpec {
                    gate_name: "systemd-default-target".into(),
                    layer: HealthLayer::Systemd,
                    required: true,
                },
                HealthGateSpec {
                    gate_name: "postgres-ready".into(),
                    layer: HealthLayer::ServerPostgres,
                    required: true,
                },
            ],
        };
        let json = serde_json::to_string(&hc).unwrap();
        let back: HealthContract = serde_json::from_str(&json).unwrap();
        assert_eq!(back.health_gates.len(), 2);
        assert_eq!(back.health_gates[0].layer, HealthLayer::Systemd);
    }
}
