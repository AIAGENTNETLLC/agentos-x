//! A/B slot metadata schema.
//!
//! AgentOS X uses three slots: `rootfs_a`, `rootfs_b` (the active/inactive A/B
//! pair) and `recovery`. Slot metadata tracks the version, digest, boot
//! attempt budget, and commit state of each slot.

use serde::{Deserialize, Serialize};

/// Physical / logical slot identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotName {
    RootfsA,
    RootfsB,
    Recovery,
}

/// Lifecycle status of a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlotStatus {
    /// Slot has been booted and validated; safe to keep as fallback.
    Good,
    /// Slot has been written but not yet committed (boot-validated).
    Pending,
    /// Slot failed validation or is unbootable.
    Bad,
}

/// Per-slot metadata persisted in the bootloader-controlled status area.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotMetadata {
    pub slot_name: SlotName,
    pub slot_status: SlotStatus,
    /// Version string of the image installed in this slot.
    pub version: String,
    /// Source SHA the image was built from.
    pub source_sha: String,
    /// `sha256:...` — rootfs digest.
    pub rootfs_digest: String,
    /// `sha256:...` — boot (kernel + initramfs) digest.
    pub boot_digest: String,
    /// Remaining boot attempts before the slot is marked `Bad`.
    pub boot_attempts_remaining: u32,
    /// RFC 3339 timestamp when the image was written to the slot.
    pub installed_at: String,
    /// RFC 3339 timestamp when the slot was committed (`Good`).
    /// `None` if the slot is still `Pending`.
    pub committed_at: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_name_serde() {
        assert_eq!(
            serde_json::to_string(&SlotName::RootfsA).unwrap(),
            r#""rootfs_a""#
        );
        let n: SlotName = serde_json::from_str(r#""recovery""#).unwrap();
        assert_eq!(n, SlotName::Recovery);
    }

    #[test]
    fn slot_status_serde() {
        assert_eq!(
            serde_json::to_string(&SlotStatus::Pending).unwrap(),
            r#""pending""#
        );
        let s: SlotStatus = serde_json::from_str(r#""bad""#).unwrap();
        assert_eq!(s, SlotStatus::Bad);
    }

    #[test]
    fn slot_metadata_optional_committed_at() {
        let meta = SlotMetadata {
            slot_name: SlotName::RootfsB,
            slot_status: SlotStatus::Pending,
            version: "1.2.3".into(),
            source_sha: "abc".into(),
            rootfs_digest: "sha256:r".into(),
            boot_digest: "sha256:b".into(),
            boot_attempts_remaining: 3,
            installed_at: "2026-07-22T01:00:00Z".into(),
            committed_at: None,
        };
        let json = serde_json::to_string(&meta).unwrap();
        assert!(json.contains(r#""committed_at":null"#));
        let back: SlotMetadata = serde_json::from_str(&json).unwrap();
        assert!(back.committed_at.is_none());
    }
}
