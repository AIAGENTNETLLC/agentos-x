//! Update state machine.
//!
//! The state machine governs the lifecycle of a single OTA update attempt.
//! Legal transitions are encoded in [`UpdateState::can_transition_to`]; any
//! transition not listed there is illegal and must be rejected by the daemon.
//!
//! ```text
//!  Idle → Checking → UpdateAvailable → Downloading → Verifying → Preflight
//!       → WritingInactiveSlot → VerifyingInactiveSlot → ReadyToReboot
//!       → Snapshotting → Rebooting → BootValidating → MigratingData
//!       → HealthChecking → Committed
//!
//!  Pre-reboot failures  → Failed (active slot unchanged)
//!  Post-reboot failures → RollbackPending → RolledBack
//! ```

use serde::{Deserialize, Serialize};

/// Lifecycle state of a single update attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateState {
    /// No update in progress.
    Idle,
    /// Checking the channel for updates.
    Checking,
    /// An update is available and waiting for user/system trigger.
    UpdateAvailable,
    /// Downloading the bundle.
    Downloading,
    /// Verifying bundle signature and composition lock.
    Verifying,
    /// Running preflight checks (space, power, disk health, quiesce, etc.).
    Preflight,
    /// Writing the inactive A/B slot.
    WritingInactiveSlot,
    /// Verifying the written inactive slot (digest, boot entry).
    VerifyingInactiveSlot,
    /// Inactive slot is ready; waiting for user confirmation to reboot.
    ReadyToReboot,
    /// Taking a pre-reboot snapshot (for rollback safety).
    Snapshotting,
    /// System is rebooting into the new slot.
    Rebooting,
    /// New slot booted; running boot-validation checks.
    BootValidating,
    /// Migrating data schema (if needed).
    MigratingData,
    /// Running post-migration health gates.
    HealthChecking,
    /// Update committed; new slot is active and marked `Good`.
    Committed,
    /// Update failed before reboot (active slot unchanged).
    Failed,
    /// Post-reboot failure; rollback is pending.
    RollbackPending,
    /// Rollback completed; system booted back into the previous good slot.
    RolledBack,
}

impl UpdateState {
    /// Returns `true` for terminal states (no further transitions possible).
    ///
    /// Terminal states: `Committed`, `Failed`, `RolledBack`.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Committed | Self::Failed | Self::RolledBack)
    }

    /// Returns `true` for states that execute *after* the reboot into the new
    /// slot.
    ///
    /// Post-reboot states: `BootValidating`, `MigratingData`,
    /// `HealthChecking`, `Committed`, `RollbackPending`, `RolledBack`.
    pub fn is_post_reboot(&self) -> bool {
        matches!(
            self,
            Self::BootValidating
                | Self::MigratingData
                | Self::HealthChecking
                | Self::Committed
                | Self::RollbackPending
                | Self::RolledBack
        )
    }

    /// Returns `true` if the transition `self → target` is legal per the
    /// update state-machine graph.
    ///
    /// Legal transitions (from spec):
    /// - `Idle → Checking`
    /// - `Checking → UpdateAvailable | Idle`
    /// - `UpdateAvailable → Downloading | Idle`
    /// - `Downloading → Verifying | Failed`
    /// - `Verifying → Preflight | Failed`
    /// - `Preflight → WritingInactiveSlot | Failed`
    /// - `WritingInactiveSlot → VerifyingInactiveSlot | Failed`
    /// - `VerifyingInactiveSlot → ReadyToReboot | Failed`
    /// - `ReadyToReboot → Snapshotting | Failed` (user confirms reboot)
    /// - `Snapshotting → Rebooting | Failed` (snapshot failure cancels switch)
    /// - `Rebooting → BootValidating` (post-reboot, new slot)
    /// - `BootValidating → MigratingData | RollbackPending`
    /// - `MigratingData → HealthChecking | RollbackPending`
    /// - `HealthChecking → Committed | RollbackPending`
    /// - `RollbackPending → RolledBack`
    /// - Terminal states allow no outgoing transitions.
    pub fn can_transition_to(&self, target: &UpdateState) -> bool {
        use UpdateState::*;
        match self {
            Idle => matches!(target, Checking),
            Checking => matches!(target, UpdateAvailable | Idle),
            UpdateAvailable => matches!(target, Downloading | Idle),
            Downloading => matches!(target, Verifying | Failed),
            Verifying => matches!(target, Preflight | Failed),
            Preflight => matches!(target, WritingInactiveSlot | Failed),
            WritingInactiveSlot => matches!(target, VerifyingInactiveSlot | Failed),
            VerifyingInactiveSlot => matches!(target, ReadyToReboot | Failed),
            ReadyToReboot => matches!(target, Snapshotting | Failed),
            Snapshotting => matches!(target, Rebooting | Failed),
            Rebooting => matches!(target, BootValidating),
            BootValidating => matches!(target, MigratingData | RollbackPending),
            MigratingData => matches!(target, HealthChecking | RollbackPending),
            HealthChecking => matches!(target, Committed | RollbackPending),
            RollbackPending => matches!(target, RolledBack),
            // Terminal states — no outgoing transitions.
            Committed | Failed | RolledBack => false,
        }
    }

    /// Stable string identifier (matches serde representation).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Checking => "checking",
            Self::UpdateAvailable => "update_available",
            Self::Downloading => "downloading",
            Self::Verifying => "verifying",
            Self::Preflight => "preflight",
            Self::WritingInactiveSlot => "writing_inactive_slot",
            Self::VerifyingInactiveSlot => "verifying_inactive_slot",
            Self::ReadyToReboot => "ready_to_reboot",
            Self::Snapshotting => "snapshotting",
            Self::Rebooting => "rebooting",
            Self::BootValidating => "boot_validating",
            Self::MigratingData => "migrating_data",
            Self::HealthChecking => "health_checking",
            Self::Committed => "committed",
            Self::Failed => "failed",
            Self::RollbackPending => "rollback_pending",
            Self::RolledBack => "rolled_back",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_states() {
        assert!(UpdateState::Committed.is_terminal());
        assert!(UpdateState::Failed.is_terminal());
        assert!(UpdateState::RolledBack.is_terminal());
        assert!(!UpdateState::Idle.is_terminal());
        assert!(!UpdateState::HealthChecking.is_terminal());
    }

    #[test]
    fn post_reboot_states() {
        assert!(UpdateState::BootValidating.is_post_reboot());
        assert!(UpdateState::MigratingData.is_post_reboot());
        assert!(UpdateState::HealthChecking.is_post_reboot());
        assert!(UpdateState::Committed.is_post_reboot());
        assert!(UpdateState::RollbackPending.is_post_reboot());
        assert!(UpdateState::RolledBack.is_post_reboot());
        assert!(!UpdateState::Rebooting.is_post_reboot());
        assert!(!UpdateState::Downloading.is_post_reboot());
    }

    #[test]
    fn legal_forward_path() {
        let path = [
            UpdateState::Idle,
            UpdateState::Checking,
            UpdateState::UpdateAvailable,
            UpdateState::Downloading,
            UpdateState::Verifying,
            UpdateState::Preflight,
            UpdateState::WritingInactiveSlot,
            UpdateState::VerifyingInactiveSlot,
            UpdateState::ReadyToReboot,
            UpdateState::Snapshotting,
            UpdateState::Rebooting,
            UpdateState::BootValidating,
            UpdateState::MigratingData,
            UpdateState::HealthChecking,
            UpdateState::Committed,
        ];
        for w in path.windows(2) {
            assert!(
                w[0].can_transition_to(&w[1]),
                "expected legal transition {:?} → {:?}",
                w[0],
                w[1]
            );
        }
    }

    #[test]
    fn pre_reboot_failure_to_failed() {
        for s in [
            UpdateState::Downloading,
            UpdateState::Verifying,
            UpdateState::Preflight,
            UpdateState::WritingInactiveSlot,
            UpdateState::VerifyingInactiveSlot,
            UpdateState::ReadyToReboot,
            UpdateState::Snapshotting,
        ] {
            assert!(s.can_transition_to(&UpdateState::Failed), "{:?} → Failed", s);
        }
    }

    #[test]
    fn post_reboot_failure_to_rollback() {
        for s in [
            UpdateState::BootValidating,
            UpdateState::MigratingData,
            UpdateState::HealthChecking,
        ] {
            assert!(
                s.can_transition_to(&UpdateState::RollbackPending),
                "{:?} → RollbackPending",
                s
            );
        }
        assert!(UpdateState::RollbackPending.can_transition_to(&UpdateState::RolledBack));
    }

    #[test]
    fn illegal_transitions_rejected() {
        assert!(!UpdateState::Idle.can_transition_to(&UpdateState::Downloading));
        assert!(!UpdateState::Committed.can_transition_to(&UpdateState::Idle));
        assert!(!UpdateState::Failed.can_transition_to(&UpdateState::Committed));
        assert!(!UpdateState::RolledBack.can_transition_to(&UpdateState::Committed));
        assert!(!UpdateState::Downloading.can_transition_to(&UpdateState::Committed));
    }

    #[test]
    fn as_str_matches_serde() {
        for s in [
            UpdateState::Idle,
            UpdateState::UpdateAvailable,
            UpdateState::BootValidating,
            UpdateState::RolledBack,
        ] {
            let json_str = serde_json::to_string(&s).unwrap();
            let expected = format!(r#""{}""#, s.as_str());
            assert_eq!(json_str, expected, "mismatch for {:?}", s);
        }
    }
}
