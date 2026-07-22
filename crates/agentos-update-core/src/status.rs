//! Live update status object.
//!
//! [`UpdateStatus`] is the canonical real-time view of an in-progress or
//! completed update. It is returned by
//! [`AgentosUpdateApi::get_status`](crate::api::AgentosUpdateApi::get_status)
//! and consumed by the UI, CLI, and D-Bus API.

use serde::{Deserialize, Serialize};

use crate::error::UpdateErrorCode;
use crate::schema::slot::SlotName;
use crate::state::UpdateState;

/// Result of a single health-gate check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthGateResult {
    /// Name of the gate (matches [`HealthGateSpec::gate_name`](crate::schema::health_contract::HealthGateSpec::gate_name)).
    pub gate_name: String,
    /// Whether the gate passed.
    pub passed: bool,
    /// Optional human-readable detail (e.g. error message on failure).
    pub detail: Option<String>,
}

/// Phase of the data-schema migration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationPhase {
    /// Pre-switch migration (before reboot into new slot).
    PreSwitch,
    /// First-boot migration (on first boot of new slot).
    FirstBoot,
    /// Post-commit migration (after health checks pass).
    PostCommit,
    /// Rollback migration (reverting to previous schema).
    Rollback,
}

/// Status of the data-schema migration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationStatus {
    pub phase: MigrationPhase,
    /// Target schema version the update is migrating to.
    pub target_schema: u32,
    /// Current schema version detected on the running system.
    pub current_schema: u32,
}

/// Canonical update status object.
///
/// This is the single source of truth for "what is the update doing right
/// now?" — it is serialized over D-Bus to UI / CLI clients.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateStatus {
    /// Version currently running on the active slot.
    pub current_version: String,
    /// Version being updated to (if an update is in progress).
    pub target_version: Option<String>,
    /// Version that was running before the current update started.
    pub previous_version: Option<String>,
    /// Currently active slot.
    pub current_slot: SlotName,
    /// Slot the update is writing to (if any).
    pub target_slot: Option<SlotName>,
    /// Current lifecycle phase.
    pub phase: UpdateState,
    /// Progress indicator `0.0`–`1.0` (phase-dependent).
    pub progress: Option<f32>,
    /// Total bytes to download (if in download phase).
    pub bytes_total: Option<u64>,
    /// Bytes downloaded so far.
    pub bytes_done: Option<u64>,
    /// Whether a reboot is required to complete the update.
    pub reboot_required: bool,
    /// Results of health-gate checks (populated during `HealthChecking`).
    pub health_gates: Vec<HealthGateResult>,
    /// Data-migration status (if a migration is in progress).
    pub data_migration: Option<MigrationStatus>,
    /// Error code from the last failure (if any).
    pub last_error_code: Option<UpdateErrorCode>,
    /// Human-readable error message from the last failure.
    pub last_error_message: Option<String>,
    /// Why a rollback was triggered (if applicable).
    pub rollback_reason: Option<String>,
    /// Source SHA of the running system.
    pub source_sha: String,
    /// Digest of the bundle being installed (if any).
    pub bundle_digest: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_phase_serde() {
        assert_eq!(
            serde_json::to_string(&MigrationPhase::PreSwitch).unwrap(),
            r#""pre_switch""#
        );
        assert_eq!(
            serde_json::to_string(&MigrationPhase::FirstBoot).unwrap(),
            r#""first_boot""#
        );
        assert_eq!(
            serde_json::to_string(&MigrationPhase::PostCommit).unwrap(),
            r#""post_commit""#
        );
        assert_eq!(
            serde_json::to_string(&MigrationPhase::Rollback).unwrap(),
            r#""rollback""#
        );
    }

    #[test]
    fn update_status_idle() {
        let status = UpdateStatus {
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
            source_sha: "abc123".into(),
            bundle_digest: None,
        };
        let json = serde_json::to_string(&status).unwrap();
        let back: UpdateStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(back.phase, UpdateState::Idle);
        assert_eq!(back.current_slot, SlotName::RootfsA);
        assert!(back.target_version.is_none());
    }

    #[test]
    fn update_status_with_health_gates() {
        let status = UpdateStatus {
            current_version: "1.0.0".into(),
            target_version: Some("1.1.0".into()),
            previous_version: Some("1.0.0".into()),
            current_slot: SlotName::RootfsB,
            target_slot: Some(SlotName::RootfsA),
            phase: UpdateState::HealthChecking,
            progress: Some(0.9),
            bytes_total: None,
            bytes_done: None,
            reboot_required: true,
            health_gates: vec![
                HealthGateResult {
                    gate_name: "systemd-default-target".into(),
                    passed: true,
                    detail: None,
                },
                HealthGateResult {
                    gate_name: "postgres-ready".into(),
                    passed: false,
                    detail: Some("connection refused".into()),
                },
            ],
            data_migration: Some(MigrationStatus {
                phase: MigrationPhase::FirstBoot,
                target_schema: 3,
                current_schema: 2,
            }),
            last_error_code: None,
            last_error_message: None,
            rollback_reason: None,
            source_sha: "abc123".into(),
            bundle_digest: Some("sha256:bundle".into()),
        };
        let json = serde_json::to_string(&status).unwrap();
        let back: UpdateStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(back.health_gates.len(), 2);
        assert!(back.health_gates[0].passed);
        assert!(!back.health_gates[1].passed);
        assert_eq!(
            back.data_migration.as_ref().unwrap().phase,
            MigrationPhase::FirstBoot
        );
        assert_eq!(back.data_migration.as_ref().unwrap().target_schema, 3);
    }
}
