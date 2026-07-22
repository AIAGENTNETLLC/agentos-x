//! Unified error codes shared across UI / CLI / API.
//!
//! [`UpdateErrorCode`] is a single enum whose discriminants serve double duty:
//! - API error codes (serialized as strings via serde).
//! - CLI exit codes (via [`UpdateErrorCode::exit_code`]).
//!
//! [`UpdateError`] wraps a code + human-readable message and implements
//! [`std::error::Error`] for use throughout the update pipeline.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Numeric / symbolic error code for every failure mode in the OTA pipeline.
///
/// Discriminant ranges:
/// - `0–9`: generic
/// - `100–199`: network / download
/// - `200–299`: signature verification
/// - `300–399`: compatibility matching
/// - `400–499`: preflight
/// - `500–599`: install / slot write
/// - `600–699`: post-reboot validation
/// - `700–799`: data migration
/// - `800–899`: health gates
/// - `900–999`: rollback
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateErrorCode {
    // ── generic ──────────────────────────────────────────────────────────
    Ok = 0,
    Unknown = 1,
    Cancelled = 2,
    Timeout = 3,

    // ── network / download ───────────────────────────────────────────────
    NetworkUnreachable = 100,
    DownloadInterrupted = 101,
    DownloadChecksumMismatch = 102,

    // ── signature verification ───────────────────────────────────────────
    ChannelManifestSignatureInvalid = 200,
    BundleSignatureInvalid = 201,
    DowngradeRejected = 202,

    // ── compatibility matching ───────────────────────────────────────────
    EditionMismatch = 300,
    ArchMismatch = 301,
    HardwareClassMismatch = 302,
    BootloaderVersionTooLow = 303,
    DataSchemaRangeMismatch = 304,

    // ── preflight ────────────────────────────────────────────────────────
    InsufficientSpace = 400,
    PowerSupplyUnstable = 401,
    DiskHealthPoor = 402,
    SnapshotCapabilityMissing = 403,
    ServiceNotQuiescable = 404,
    UnsupportedEtcDrift = 405,

    // ── install / slot write ─────────────────────────────────────────────
    InactiveSlotWriteFailed = 500,
    InactiveSlotVerifyFailed = 501,
    BootEntryWriteFailed = 502,

    // ── post-reboot validation ───────────────────────────────────────────
    BootValidationFailed = 600,
    KernelPanic = 601,
    InitramfsMountFailed = 602,
    SystemdUnitTimeout = 603,

    // ── data migration ───────────────────────────────────────────────────
    MigrationFailed = 700,
    PgCheckpointFailed = 701,
    SchemaMismatch = 702,
    SnapshotFailed = 703,

    // ── health gates ─────────────────────────────────────────────────────
    HealthGateFailed = 800,
    AgentxHealthFailed = 801,
    UiHealthFailed = 802,
    SecurityGateFailed = 803,

    // ── rollback ─────────────────────────────────────────────────────────
    RollbackFailed = 900,
    BothSlotsUnbootable = 901,

    // ── edition transition ───────────────────────────────────────────────
    /// Edition transition not in the allowed list (e.g. Desktop → Server is
    /// not open by default; only Server → Desktop is allowed).
    EditionTransitionNotAllowed = 902,
}

impl UpdateErrorCode {
    /// Return the numeric code as `u32`.
    pub fn as_u32(&self) -> u32 {
        *self as u32
    }

    /// CLI exit code — shares the same discriminant as the API error code.
    ///
    /// Values `0–255` fit in a POSIX exit code; codes ≥ 256 wrap around via
    /// modulo 256 (the underlying `u32` discriminant is preserved in the API
    /// layer via [`as_u32`](Self::as_u32)).
    pub fn exit_code(&self) -> i32 {
        (*self as u32 % 256) as i32
    }

    /// Short kebab-case identifier suitable for logging and structured
    /// diagnostics (e.g. `agentx-health-failed`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Unknown => "unknown",
            Self::Cancelled => "cancelled",
            Self::Timeout => "timeout",
            Self::NetworkUnreachable => "network-unreachable",
            Self::DownloadInterrupted => "download-interrupted",
            Self::DownloadChecksumMismatch => "download-checksum-mismatch",
            Self::ChannelManifestSignatureInvalid => "channel-manifest-signature-invalid",
            Self::BundleSignatureInvalid => "bundle-signature-invalid",
            Self::DowngradeRejected => "downgrade-rejected",
            Self::EditionMismatch => "edition-mismatch",
            Self::ArchMismatch => "arch-mismatch",
            Self::HardwareClassMismatch => "hardware-class-mismatch",
            Self::BootloaderVersionTooLow => "bootloader-version-too-low",
            Self::DataSchemaRangeMismatch => "data-schema-range-mismatch",
            Self::InsufficientSpace => "insufficient-space",
            Self::PowerSupplyUnstable => "power-supply-unstable",
            Self::DiskHealthPoor => "disk-health-poor",
            Self::SnapshotCapabilityMissing => "snapshot-capability-missing",
            Self::ServiceNotQuiescable => "service-not-quiescable",
            Self::UnsupportedEtcDrift => "unsupported-etc-drift",
            Self::InactiveSlotWriteFailed => "inactive-slot-write-failed",
            Self::InactiveSlotVerifyFailed => "inactive-slot-verify-failed",
            Self::BootEntryWriteFailed => "boot-entry-write-failed",
            Self::BootValidationFailed => "boot-validation-failed",
            Self::KernelPanic => "kernel-panic",
            Self::InitramfsMountFailed => "initramfs-mount-failed",
            Self::SystemdUnitTimeout => "systemd-unit-timeout",
            Self::MigrationFailed => "migration-failed",
            Self::PgCheckpointFailed => "pg-checkpoint-failed",
            Self::SchemaMismatch => "schema-mismatch",
            Self::SnapshotFailed => "snapshot-failed",
            Self::HealthGateFailed => "health-gate-failed",
            Self::AgentxHealthFailed => "agentx-health-failed",
            Self::UiHealthFailed => "ui-health-failed",
            Self::SecurityGateFailed => "security-gate-failed",
            Self::RollbackFailed => "rollback-failed",
            Self::BothSlotsUnbootable => "both-slots-unbootable",
            Self::EditionTransitionNotAllowed => "edition-transition-not-allowed",
        }
    }
}

impl fmt::Display for UpdateErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Concrete error type carrying a code and a descriptive message.
///
/// Implements [`std::error::Error`] for interoperability with `?` and the
/// broader Rust error-handling ecosystem.
#[derive(Debug, Clone)]
pub struct UpdateError {
    pub code: UpdateErrorCode,
    pub message: String,
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}({})] {}", self.code, self.code.as_u32(), self.message)
    }
}

impl std::error::Error for UpdateError {}

impl UpdateError {
    /// Create a new error from a code and message.
    pub fn new(code: UpdateErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl From<UpdateErrorCode> for UpdateError {
    /// Convert a bare code into an error with an empty message.
    fn from(code: UpdateErrorCode) -> Self {
        Self::new(code, String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_code_wraps_modulo_256() {
        assert_eq!(UpdateErrorCode::Ok.exit_code(), 0);
        assert_eq!(UpdateErrorCode::Unknown.exit_code(), 1);
        assert_eq!(UpdateErrorCode::BothSlotsUnbootable.exit_code(), 901 % 256);
    }

    #[test]
    fn as_u32_preserves_full_discriminant() {
        assert_eq!(UpdateErrorCode::BothSlotsUnbootable.as_u32(), 901);
    }

    #[test]
    fn display_includes_code_and_message() {
        let err = UpdateError::new(UpdateErrorCode::InsufficientSpace, "need 2 GiB");
        let s = format!("{err}");
        assert!(s.contains("insufficient-space"));
        assert!(s.contains("need 2 GiB"));
        assert!(s.contains("400"));
    }
}
