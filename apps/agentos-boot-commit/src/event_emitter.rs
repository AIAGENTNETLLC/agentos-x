//! Boot-commit event emission helpers (spec Task 19 — remaining 10 events).
//!
//! This module provides:
//! - [`build_boot_commit_context`]: constructs an [`EventContext`] from
//!   `state.json` + `composition.lock.json`, with sensible defaults when
//!   either file is missing (the boot-commit service may run before
//!   `agentos-updated` has written a usable state file).
//! - [`emit_boot_commit_event`]: best-effort event emission. Failures are
//!   logged via `tracing::warn!` and never propagated — event emission is
//!   an observability side-channel and MUST NOT alter the commit/rollback
//!   outcome.
//!
//! The 10 events emitted here complement the 10 already emitted by the
//! orchestrator (`crates/agentos-update-core/src/service/orchestrator.rs`),
//! covering the post-reboot half of the OTA lifecycle:
//! `BootedPendingSlot`, `MigrationStarted`, `MigrationCompleted`,
//! `MigrationFailed`, `HealthGatePassed`, `HealthGateFailed`,
//! `SlotCommitted`, `RollbackRequested`, `RollbackCompleted`,
//! `RollbackFailed`.

use std::path::Path;

use agentos_update_core::schema::composition::CompositionLock;
use agentos_update_core::schema::slot::SlotName;
use agentos_update_core::service::evidence::{EventContext, EventEmitter, EventType};
use agentos_update_core::service::state_machine::UpdateStateMachine;

use serde_json::Value as JsonValue;
use tracing::warn;

/// Default path to the persisted state file (written by `agentos-updated`).
pub const DEFAULT_STATE_PATH: &str = "/var/lib/agentos-update/state.json";

/// Default path to the events JSONL file (shared with `agentos-updated`).
pub const DEFAULT_EVENTS_PATH: &str = "/var/lib/agentos-update/events.jsonl";

/// Default path to the composition lock (embedded in the image).
pub const DEFAULT_COMPOSITION_LOCK_PATH: &str = "/etc/agentos/composition.lock.json";

/// Default path to the kernel boot ID (used to derive a transaction id when
/// `state.json` is unavailable).
pub const DEFAULT_BOOT_ID_PATH: &str = "/proc/sys/kernel/random/boot_id";

/// Default path to the machine ID (used as the device identifier source).
pub const DEFAULT_MACHINE_ID_PATH: &str = "/etc/machine-id";

/// Build an [`EventContext`] for the boot-commit service.
///
/// Reads `state.json` (if present) for `source_sha` / `bundle_digest` /
/// version range / slot, and falls back to `composition.lock.json` for
/// `source_sha` / `bundle_digest` (rootfs digest). The `transaction_id` is
/// derived from the kernel boot ID — `state.json` does not carry it (it
/// lives only in the orchestrator's in-memory `EvidenceCollector`). The
/// `device_id_redacted` is derived from `/etc/machine-id` via
/// [`redact_device_id`].
///
/// All file reads are best-effort: missing files yield empty strings or
/// `"unknown"` defaults, never errors. The boot-commit service must be able
/// to emit events even when the system is in a partially-initialised state
/// (e.g. first boot before `agentos-updated` has run).
pub fn build_boot_commit_context(
    state_path: &Path,
    composition_lock_path: &Path,
    boot_id_path: &Path,
    machine_id_path: &Path,
) -> EventContext {
    // transaction_id: derived from boot_id (state.json has no tx id field).
    let boot_id = std::fs::read_to_string(boot_id_path)
        .unwrap_or_default()
        .trim()
        .to_string();
    let transaction_id = if boot_id.is_empty() {
        format!("boot-commit-{}", std::process::id())
    } else {
        format!("boot-{boot_id}")
    };

    // device_id: from /etc/machine-id, redacted. Fall back to boot_id when
    // machine-id is unavailable (e.g. containers / test environments).
    let machine_id = std::fs::read_to_string(machine_id_path)
        .unwrap_or_default()
        .trim()
        .to_string();
    let device_id_raw = if machine_id.is_empty() {
        boot_id.clone()
    } else {
        machine_id
    };

    // composition.lock.json (best-effort).
    let comp_lock = read_composition_lock_at(composition_lock_path);

    // state.json (best-effort).
    let state = UpdateStateMachine::load_state(state_path).ok();
    let status = state.as_ref().map(|s| &s.status);

    // source_sha: prefer state.json, fall back to composition lock.
    let source_sha = status
        .and_then(|s| {
            if s.source_sha.is_empty() {
                None
            } else {
                Some(s.source_sha.clone())
            }
        })
        .or_else(|| comp_lock.as_ref().map(|l| l.source_sha.clone()))
        .unwrap_or_else(|| "unknown".to_string());

    // bundle_digest: prefer state.json, fall back to composition lock's
    // rootfs_digest (the closest analogue when no bundle was downloaded
    // directly by boot-commit).
    let bundle_digest = status
        .and_then(|s| s.bundle_digest.clone())
        .or_else(|| comp_lock.as_ref().map(|l| l.rootfs_digest.clone()))
        .unwrap_or_default();

    // from_version: previous_version if set, else current_version.
    let from_version = status
        .and_then(|s| {
            s.previous_version
                .clone()
                .or_else(|| Some(s.current_version.clone()))
        })
        .unwrap_or_else(|| "unknown".to_string());

    // to_version: target_version if set, else current_version.
    let to_version = status
        .and_then(|s| {
            s.target_version
                .clone()
                .or_else(|| Some(s.current_version.clone()))
        })
        .unwrap_or_else(|| "unknown".to_string());

    // slot: target_slot if set, else current_slot.
    let slot = status
        .and_then(|s| s.target_slot.or(Some(s.current_slot)))
        .map(slot_name_as_str)
        .unwrap_or("unknown")
        .to_string();

    EventContext::new(transaction_id, device_id_raw, source_sha)
        .with_bundle_digest(bundle_digest)
        .with_version_range(from_version, to_version)
        .with_slot(slot)
}

/// Best-effort read of the composition lock from `path` (sync version of
/// `health_gates::read_composition_lock`, which is async).
///
/// Returns `None` if the file is absent or unparseable. Callers treat
/// `None` as "no manifest available — fall back to state.json defaults".
pub fn read_composition_lock_at(path: &Path) -> Option<CompositionLock> {
    let content = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

/// Best-effort structured event emission (spec Task 19).
///
/// Failures are logged via `tracing::warn!` and never propagated — event
/// emission is an observability side-channel and MUST NOT alter the
/// commit/rollback outcome. This mirrors the orchestrator's
/// `emit_event` pattern (`if let Err(e) = ... { log::warn!(...) }`).
pub fn emit_boot_commit_event(
    emitter: &EventEmitter,
    ctx: &EventContext,
    event_type: EventType,
    error_code: Option<u32>,
    message: Option<String>,
    extra: JsonValue,
) {
    if let Err(e) = emitter.emit_with_context(event_type, ctx, error_code, message, extra) {
        warn!(
            "agentos-boot-commit: event emit {:?} failed: {}",
            event_type, e.message
        );
    }
}

/// Return the canonical snake_case string for a [`SlotName`] (matches the
/// serde representation). Mirrors the helper in `orchestrator.rs` without
/// modifying `slot.rs`.
fn slot_name_as_str(s: SlotName) -> &'static str {
    match s {
        SlotName::RootfsA => "rootfs_a",
        SlotName::RootfsB => "rootfs_b",
        SlotName::Recovery => "recovery",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentos_update_core::schema::slot::SlotName;
    use agentos_update_core::service::evidence::UpdateEvent;
    use agentos_update_core::service::state_machine::StateSnapshot;
    use agentos_update_core::state::UpdateState;
    use agentos_update_core::status::UpdateStatus;

    /// Write a minimal valid `state.json` (a `StateSnapshot`) to `path`.
    fn write_state_json(path: &Path, status: &UpdateStatus, state: UpdateState) {
        let snap = StateSnapshot {
            state,
            status: status.clone(),
        };
        let json = serde_json::to_string(&snap).unwrap();
        std::fs::write(path, json).unwrap();
    }

    fn sample_status() -> UpdateStatus {
        UpdateStatus {
            current_version: "1.1.0".into(),
            target_version: Some("1.1.0".into()),
            previous_version: Some("1.0.0".into()),
            current_slot: SlotName::RootfsB,
            target_slot: Some(SlotName::RootfsB),
            phase: UpdateState::BootValidating,
            progress: None,
            bytes_total: None,
            bytes_done: None,
            reboot_required: true,
            health_gates: vec![],
            data_migration: None,
            last_error_code: None,
            last_error_message: None,
            rollback_reason: None,
            source_sha: "sha-from-state".into(),
            bundle_digest: Some("sha256:bundle-from-state".into()),
        }
    }

    #[test]
    fn build_boot_commit_context_reads_state_json() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("state.json");
        let comp_lock_path = dir.path().join("composition.lock.json");
        let boot_id_path = dir.path().join("boot_id");
        let machine_id_path = dir.path().join("machine-id");

        write_state_json(&state_path, &sample_status(), UpdateState::BootValidating);
        std::fs::write(&boot_id_path, "abc-def-12345\n").unwrap();
        std::fs::write(&machine_id_path, "machine123\n").unwrap();
        // composition.lock.json is intentionally absent — state.json should
        // take priority for source_sha / bundle_digest.

        let ctx = build_boot_commit_context(
            &state_path,
            &comp_lock_path,
            &boot_id_path,
            &machine_id_path,
        );

        // transaction_id derived from boot_id.
        assert!(
            ctx.transaction_id.starts_with("boot-abc-def-12345"),
            "transaction_id should be derived from boot_id, got {}",
            ctx.transaction_id
        );
        // device_id_redacted: machine-id was "machine123", must be redacted
        // (raw value must NOT appear).
        assert!(
            !ctx.device_id_redacted.contains("machine123"),
            "raw machine id must not appear in redacted form, got {}",
            ctx.device_id_redacted
        );
        assert!(
            ctx.device_id_redacted.contains("..."),
            "redacted id must contain '...' separator, got {}",
            ctx.device_id_redacted
        );
        // source_sha / bundle_digest from state.json.
        assert_eq!(ctx.source_sha, "sha-from-state");
        assert_eq!(ctx.bundle_digest, "sha256:bundle-from-state");
        // from_version / to_version from state.json.
        assert_eq!(ctx.from_version.as_deref(), Some("1.0.0"));
        assert_eq!(ctx.to_version.as_deref(), Some("1.1.0"));
        // slot from state.json target_slot.
        assert_eq!(ctx.slot.as_deref(), Some("rootfs_b"));
    }

    #[test]
    fn emit_booted_pending_slot_event_has_correct_event_type() {
        let dir = tempfile::tempdir().unwrap();
        let events_path = dir.path().join("events.jsonl");
        let emitter = EventEmitter::with_timestamp_fn(
            events_path.clone(),
            Box::new(|| 1_700_000_000_000u64),
        );
        let ctx = EventContext::new("tx-boot-1", "device-raw-1", "sha-src")
            .with_slot("rootfs_b");

        emit_boot_commit_event(
            &emitter,
            &ctx,
            EventType::BootedPendingSlot,
            None,
            Some("booted into pending slot".into()),
            serde_json::json!({"slot": "rootfs_b"}),
        );

        let bytes = std::fs::read(&events_path).unwrap();
        let ev: UpdateEvent = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(ev.event_type, EventType::BootedPendingSlot);
        assert_eq!(ev.transaction_id, "tx-boot-1");
        assert_eq!(ev.slot.as_deref(), Some("rootfs_b"));
        assert_eq!(ev.timestamp, 1_700_000_000_000u64);
        assert_eq!(ev.extra["slot"], "rootfs_b");
    }

    #[test]
    fn emit_health_gate_failed_includes_gate_name_and_error_code() {
        let dir = tempfile::tempdir().unwrap();
        let events_path = dir.path().join("events.jsonl");
        let emitter = EventEmitter::with_timestamp_fn(
            events_path.clone(),
            Box::new(|| 1_700_000_001_000u64),
        );
        let ctx = EventContext::new("tx-gate-1", "device-raw-2", "sha-src")
            .with_slot("rootfs_b");

        let gate_name = "systemd";
        let reason = "critical unit failed";
        let error_code = agentos_update_core::error::UpdateErrorCode::HealthGateFailed.as_u32();

        emit_boot_commit_event(
            &emitter,
            &ctx,
            EventType::HealthGateFailed,
            Some(error_code),
            Some(reason.to_string()),
            serde_json::json!({"gate": gate_name, "reason": reason}),
        );

        let bytes = std::fs::read(&events_path).unwrap();
        let ev: UpdateEvent = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(ev.event_type, EventType::HealthGateFailed);
        assert_eq!(ev.error_code, Some(error_code));
        assert_eq!(ev.extra["gate"], gate_name);
        assert_eq!(ev.extra["reason"], reason);
        assert_eq!(ev.message.as_deref(), Some(reason));
    }
}
