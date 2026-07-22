//! `composition.lock.json` schema.
//!
//! The composition lock pins every build artifact that constitutes an AgentOS
//! image: kernel, initramfs, rootfs, control-center, agentx, UI, SBOM, etc.
//! It is embedded inside (or referenced by) the RAUC bundle manifest and is
//! the single source of truth for "what exactly is in this update".

use serde::{Deserialize, Serialize};

/// Product edition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edition {
    Desktop,
    Server,
}

/// CPU architecture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Arch {
    Amd64,
    Arm64,
}

/// Corresponds 1:1 to `composition.lock.json`.
///
/// `source_sha` is the full git SHA of the `agentos-x` repository (the
/// `AgentOS-Sources` tree is checked in-tree, so it has no separate SHA).
/// All digest fields use the `sha256:<hex>` format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompositionLock {
    /// Full SHA of the `agentos-x` repo.
    pub source_sha: String,
    /// `desktop` or `server`.
    pub edition: Edition,
    /// `amd64` or `arm64`.
    pub arch: Arch,
    /// Supported hardware profile identifier.
    pub hardware_class: String,
    /// `sha256:...` = sha256(`package-pins.json`).
    pub package_pins_digest: String,
    /// Exact kernel version string.
    pub kernel: String,
    /// `sha256:...`
    pub initramfs_digest: String,
    /// `sha256:...`
    pub rootfs_digest: String,
    /// Control-center build identifier.
    pub control_center_build_id: String,
    /// `sha256:...` — agentx binary digest.
    pub agentx_digest: String,
    /// `sha256:...` — UI bundle digest.
    pub ui_digest: String,
    /// Target data schema version the image expects.
    pub data_schema_to: u32,
    /// `sha256:...` — SBOM digest.
    pub sbom_digest: String,
    /// Builder identity (e.g. key fingerprint / CI runner ID).
    pub builder_identity: String,
    /// RFC 3339 build timestamp.
    pub build_timestamp: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edition_serde_roundtrip() {
        let json = serde_json::to_string(&Edition::Desktop).unwrap();
        assert_eq!(json, r#""desktop""#);
        let e: Edition = serde_json::from_str(r#""server""#).unwrap();
        assert_eq!(e, Edition::Server);
    }

    #[test]
    fn arch_serde_roundtrip() {
        let json = serde_json::to_string(&Arch::Arm64).unwrap();
        assert_eq!(json, r#""arm64""#);
        let a: Arch = serde_json::from_str(r#""amd64""#).unwrap();
        assert_eq!(a, Arch::Amd64);
    }

    #[test]
    fn composition_lock_roundtrip() {
        let lock = CompositionLock {
            source_sha: "abc123".into(),
            edition: Edition::Desktop,
            arch: Arch::Amd64,
            hardware_class: "generic".into(),
            package_pins_digest: "sha256:deadbeef".into(),
            kernel: "6.1.0-agentos".into(),
            initramfs_digest: "sha256:cafe".into(),
            rootfs_digest: "sha256:babe".into(),
            control_center_build_id: "cc-42".into(),
            agentx_digest: "sha256:face".into(),
            ui_digest: "sha256:food".into(),
            data_schema_to: 3,
            sbom_digest: "sha256:sbom".into(),
            builder_identity: "builder@ci".into(),
            build_timestamp: "2026-07-22T00:00:00Z".into(),
        };
        let json = serde_json::to_string(&lock).unwrap();
        let back: CompositionLock = serde_json::from_str(&json).unwrap();
        assert_eq!(back.source_sha, "abc123");
        assert_eq!(back.edition, Edition::Desktop);
        assert_eq!(back.data_schema_to, 3);
    }
}
