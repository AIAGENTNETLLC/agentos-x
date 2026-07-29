//! Persistent state machine for the update daemon.
//!
//! [`UpdateStateMachine`] wraps the in-memory [`UpdateState`] + [`UpdateStatus`]
//! pair and provides:
//!
//! - **Legal transition enforcement** via [`UpdateState::can_transition_to`].
//! - **Atomic persistence** to disk (write tmp → fsync → rename) so a crash
//!   mid-write never leaves a half-written state file.
//! - **Reconstruction from bootloader/RAUC facts** when no state file exists
//!   or the file is corrupt.
//!
//! The state file lives at `<state-dir>/state.json` and is owned by
//! `agentos-updated`. Other system components (boot-commit service, CLI) read
//! it through the D-Bus API rather than touching the file directly.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{UpdateError, UpdateErrorCode};
use crate::schema::slot::{SlotMetadata, SlotName, SlotStatus as SlotLifecycle};
use crate::state::UpdateState;
use crate::status::UpdateStatus;

/// Snapshot of RAUC's view of the slots — used by
/// [`UpdateStateMachine::reconstruct_from_facts`] when no persisted state file
/// is available.
///
/// Mirrors the fields exposed by `rauc status --output-format=json` plus the
/// AgentOS-specific pending-commit flag.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RaucStatus {
    /// Whether RAUC reports a pending boot into a freshly-written slot.
    pub pending_commit: bool,
    /// Currently active slot per RAUC.
    pub active_slot: SlotName,
    /// RAUC operation in progress, if any (`"idle"`, `"installing"`, etc.).
    pub operation: String,
    /// 0.0–1.0 progress of the in-progress RAUC operation.
    pub progress: f32,
}

/// In-memory state machine: the (state, status) pair plus the persisted path.
///
/// Clone is intentionally **not** derived — the daemon holds a single instance
/// behind a `Mutex`/`RwLock`. [`save_state`] writes a snapshot to disk without
/// consuming `self`.
#[derive(Debug)]
pub struct UpdateStateMachine {
    pub state: UpdateState,
    pub status: UpdateStatus,
}

impl UpdateStateMachine {
    /// Construct a fresh state machine in the [`Idle`](UpdateState::Idle) phase.
    pub fn new(status: UpdateStatus) -> Self {
        Self {
            state: UpdateState::Idle,
            status,
        }
    }

    /// Attempt to transition to `target`. Returns
    /// [`UpdateError`] with code [`Unknown`](UpdateErrorCode::Unknown) if the
    /// transition is illegal per [`UpdateState::can_transition_to`].
    pub fn transition_to(&mut self, target: UpdateState) -> Result<(), UpdateError> {
        if !self.state.can_transition_to(&target) {
            return Err(UpdateError::new(
                UpdateErrorCode::Unknown,
                format!(
                    "illegal state transition: {:?} → {:?}",
                    self.state, target
                ),
            ));
        }
        self.state = target;
        self.status.phase = target;
        Ok(())
    }

    /// Return a clone of the current live status.
    pub fn current_status(&self) -> UpdateStatus {
        self.status.clone()
    }

    /// Current phase.
    pub fn current(&self) -> UpdateState {
        self.state
    }

    /// Force Idle (product re-check after terminal / available). Bypasses graph.
    pub fn force_idle(&mut self) {
        self.state = UpdateState::Idle;
        self.status.phase = UpdateState::Idle;
        self.status.progress = None;
        self.status.last_error_code = None;
        // keep last_error_message for UI until next check overwrites
    }

    /// Atomically persist the (state, status) snapshot to `path`.
    ///
    /// Atomicity recipe: write to `<path>.tmp` → `fsync` → `rename` over the
    /// final path. The rename is atomic on POSIX filesystems, so a crash
    /// leaves either the previous file or the new file — never a torn write.
    pub fn save_state(&self, path: &Path) -> Result<(), UpdateError> {
        let snapshot = StateSnapshot {
            state: self.state,
            status: self.status.clone(),
        };
        let bytes = serde_json::to_vec(&snapshot).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("state serialization failed: {e}"),
            )
        })?;

        let tmp = tmp_path(path);
        // Write to tmp file.
        std::fs::write(&tmp, &bytes).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("failed to write state tmp file {}: {e}", tmp.display()),
            )
        })?;
        // fsync the tmp file.
        let file = std::fs::File::open(&tmp).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("failed to open state tmp file for fsync: {e}"),
            )
        })?;
        file.sync_all().map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("fsync state tmp file failed: {e}"),
            )
        })?;
        drop(file);
        // Atomic rename.
        std::fs::rename(&tmp, path).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!(
                    "failed to rename state tmp file {} → {}: {e}",
                    tmp.display(),
                    path.display()
                ),
            )
        })?;
        Ok(())
    }

    /// Load a previously persisted state file.
    ///
    /// Returns [`UpdateError`] (code [`Unknown`](UpdateErrorCode::Unknown)) if
    /// the file is missing, unreadable, or contains invalid JSON.
    pub fn load_state(path: &Path) -> Result<Self, UpdateError> {
        let bytes = std::fs::read(path).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("failed to read state file {}: {e}", path.display()),
            )
        })?;
        let snap: StateSnapshot = serde_json::from_slice(&bytes).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("failed to parse state file {}: {e}", path.display()),
            )
        })?;
        Ok(Self {
            state: snap.state,
            status: snap.status,
        })
    }

    /// Reconstruct the state machine from on-disk facts (slot metadata from
    /// RAUC + the RAUC operation view) when no usable state file exists.
    ///
    /// Decision matrix:
    /// - If any slot is [`SlotLifecycle::Pending`] and `rauc_status.pending_commit`
    ///   is true → [`BootValidating`](UpdateState::BootValidating) (boot-commit
    ///   service should be running).
    /// - If `rauc_status.operation` is `"installing"` →
    ///   [`WritingInactiveSlot`](UpdateState::WritingInactiveSlot).
    /// - Otherwise → [`Idle`](UpdateState::Idle).
    pub fn reconstruct_from_facts(
        slot_status: &[SlotMetadata],
        rauc_status: &RaucStatus,
    ) -> Self {
        let pending_slot_exists = slot_status
            .iter()
            .any(|s| s.slot_status == SlotLifecycle::Pending);

        let state = if pending_slot_exists && rauc_status.pending_commit {
            UpdateState::BootValidating
        } else if rauc_status.operation == "installing" {
            UpdateState::WritingInactiveSlot
        } else {
            UpdateState::Idle
        };

        let active_slot = rauc_status.active_slot;
        let active_meta = slot_status
            .iter()
            .find(|s| s.slot_name == active_slot);
        let current_version = active_meta
            .map(|m| m.version.clone())
            .unwrap_or_else(|| "unknown".to_string());
        let source_sha = active_meta
            .map(|m| m.source_sha.clone())
            .unwrap_or_else(|| "unknown".to_string());

        let status = UpdateStatus {
            current_version,
            target_version: None,
            previous_version: None,
            current_slot: active_slot,
            target_slot: None,
            phase: state,
            progress: if state == UpdateState::WritingInactiveSlot {
                Some(rauc_status.progress)
            } else {
                None
            },
            bytes_total: None,
            bytes_done: None,
            reboot_required: matches!(state, UpdateState::BootValidating),
            health_gates: vec![],
            data_migration: None,
            last_error_code: None,
            last_error_message: None,
            rollback_reason: None,
            source_sha,
            bundle_digest: None,
        };

        Self { state, status }
    }
}

/// Serialized form of [`UpdateStateMachine`] — just (state, status).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateSnapshot {
    pub state: UpdateState,
    pub status: UpdateStatus,
}

/// Build the tmp-file path: `<dir>/.<file>.tmp.<pid>`.
///
/// Including the PID avoids collisions between concurrent save attempts from
/// different processes (e.g. boot-commit + agentos-updated).
fn tmp_path(path: &Path) -> PathBuf {
    let mut tmp = path.to_path_buf();
    let pid = std::process::id();
    if let Some(file_name) = path.file_name().and_then(|s| s.to_str()) {
        let tmp_name = format!(".{}.tmp.{}", file_name, pid);
        tmp.set_file_name(tmp_name);
    }
    tmp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::slot::{SlotMetadata, SlotName, SlotStatus as SlotLifecycle};

    fn idle_status() -> UpdateStatus {
        UpdateStatus {
            current_version: "1.0.0".into(),
            target_version: None,
            previous_version: None,
            current_slot: SlotName::RootfsA,
            target_slot: None,
            phase: UpdateState::Idle,
            progress: None,
            bytes_total: None,
            bytes_done: None,
            reboot_required: false,
            health_gates: vec![],
            data_migration: None,
            last_error_code: None,
            last_error_message: None,
            rollback_reason: None,
            source_sha: "abc".into(),
            bundle_digest: None,
        }
    }

    #[test]
    fn transition_legal_forward() {
        let mut sm = UpdateStateMachine::new(idle_status());
        sm.transition_to(UpdateState::Checking).unwrap();
        sm.transition_to(UpdateState::UpdateAvailable).unwrap();
        sm.transition_to(UpdateState::Downloading).unwrap();
        assert_eq!(sm.state, UpdateState::Downloading);
        assert_eq!(sm.status.phase, UpdateState::Downloading);
    }

    #[test]
    fn transition_illegal_rejected() {
        let mut sm = UpdateStateMachine::new(idle_status());
        let err = sm.transition_to(UpdateState::Downloading).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::Unknown);
        assert!(err.message.contains("illegal state transition"));
        assert_eq!(sm.state, UpdateState::Idle);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");

        let mut sm = UpdateStateMachine::new(idle_status());
        sm.transition_to(UpdateState::Checking).unwrap();
        sm.status.target_version = Some("1.2.0".into());
        sm.save_state(&path).unwrap();

        let loaded = UpdateStateMachine::load_state(&path).unwrap();
        assert_eq!(loaded.state, UpdateState::Checking);
        assert_eq!(loaded.status.target_version.as_deref(), Some("1.2.0"));
    }

    #[test]
    fn save_state_atomic_tmp_cleaned() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let sm = UpdateStateMachine::new(idle_status());
        sm.save_state(&path).unwrap();

        // Final file exists, no leftover tmp file.
        assert!(path.exists());
        let entries: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        // Only `state.json` should be present.
        let names: Vec<String> = entries
            .iter()
            .map(|e| e.as_ref().unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["state.json".to_string()]);
    }

    #[test]
    fn load_missing_file_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nonexistent.json");
        let err = UpdateStateMachine::load_state(&path).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::Unknown);
        assert!(err.message.contains("failed to read state file"));
    }

    #[test]
    fn load_corrupt_file_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        std::fs::write(&path, b"not valid json").unwrap();
        let err = UpdateStateMachine::load_state(&path).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::Unknown);
        assert!(err.message.contains("failed to parse state file"));
    }

    #[test]
    fn reconstruct_from_facts_idle() {
        let slots = vec![
            SlotMetadata {
                slot_name: SlotName::RootfsA,
                slot_status: SlotLifecycle::Good,
                version: "1.0.0".into(),
                source_sha: "sha-src".into(),
                rootfs_digest: "sha256:r".into(),
                boot_digest: "sha256:b".into(),
                boot_attempts_remaining: 0,
                installed_at: "2026-01-01T00:00:00Z".into(),
                committed_at: Some("2026-01-01T00:00:00Z".into()),
            },
            SlotMetadata {
                slot_name: SlotName::RootfsB,
                slot_status: SlotLifecycle::Good,
                version: "0.9.0".into(),
                source_sha: "sha-old".into(),
                rootfs_digest: "sha256:r2".into(),
                boot_digest: "sha256:b2".into(),
                boot_attempts_remaining: 0,
                installed_at: "2025-12-01T00:00:00Z".into(),
                committed_at: Some("2025-12-01T00:00:00Z".into()),
            },
        ];
        let rauc = RaucStatus {
            pending_commit: false,
            active_slot: SlotName::RootfsA,
            operation: "idle".into(),
            progress: 0.0,
        };
        let sm = UpdateStateMachine::reconstruct_from_facts(&slots, &rauc);
        assert_eq!(sm.state, UpdateState::Idle);
        assert_eq!(sm.status.current_version, "1.0.0");
        assert_eq!(sm.status.source_sha, "sha-src");
        assert!(!sm.status.reboot_required);
    }

    #[test]
    fn reconstruct_from_facts_pending_commit() {
        let slots = vec![
            SlotMetadata {
                slot_name: SlotName::RootfsA,
                slot_status: SlotLifecycle::Good,
                version: "1.0.0".into(),
                source_sha: "sha-a".into(),
                rootfs_digest: "sha256:ra".into(),
                boot_digest: "sha256:ba".into(),
                boot_attempts_remaining: 0,
                installed_at: "2026-01-01T00:00:00Z".into(),
                committed_at: Some("2026-01-01T00:00:00Z".into()),
            },
            SlotMetadata {
                slot_name: SlotName::RootfsB,
                slot_status: SlotLifecycle::Pending,
                version: "1.1.0".into(),
                source_sha: "sha-b".into(),
                rootfs_digest: "sha256:rb".into(),
                boot_digest: "sha256:bb".into(),
                boot_attempts_remaining: 3,
                installed_at: "2026-07-22T00:00:00Z".into(),
                committed_at: None,
            },
        ];
        let rauc = RaucStatus {
            pending_commit: true,
            active_slot: SlotName::RootfsB,
            operation: "idle".into(),
            progress: 0.0,
        };
        let sm = UpdateStateMachine::reconstruct_from_facts(&slots, &rauc);
        assert_eq!(sm.state, UpdateState::BootValidating);
        assert_eq!(sm.status.current_slot, SlotName::RootfsB);
        assert_eq!(sm.status.current_version, "1.1.0");
        assert!(sm.status.reboot_required);
    }

    #[test]
    fn reconstruct_from_facts_installing() {
        let slots = vec![SlotMetadata {
            slot_name: SlotName::RootfsA,
            slot_status: SlotLifecycle::Good,
            version: "1.0.0".into(),
            source_sha: "sha".into(),
            rootfs_digest: "sha256:r".into(),
            boot_digest: "sha256:b".into(),
            boot_attempts_remaining: 0,
            installed_at: "2026-01-01T00:00:00Z".into(),
            committed_at: Some("2026-01-01T00:00:00Z".into()),
        }];
        let rauc = RaucStatus {
            pending_commit: false,
            active_slot: SlotName::RootfsA,
            operation: "installing".into(),
            progress: 0.42,
        };
        let sm = UpdateStateMachine::reconstruct_from_facts(&slots, &rauc);
        assert_eq!(sm.state, UpdateState::WritingInactiveSlot);
        assert_eq!(sm.status.progress, Some(0.42));
    }

    #[test]
    fn current_status_returns_clone() {
        let sm = UpdateStateMachine::new(idle_status());
        let s1 = sm.current_status();
        let s2 = sm.current_status();
        assert_eq!(s1.current_version, s2.current_version);
        assert_eq!(s1.phase, s2.phase);
    }
}
