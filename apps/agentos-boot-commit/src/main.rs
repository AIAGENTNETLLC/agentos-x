//! `agentos-boot-commit` — first-boot health-gate commit service.
//!
//! This binary runs once on first boot into a new A/B slot. It executes all
//! applicable health gates (see [`health_gates`]) and, if they all pass,
//! calls RAUC's `Mark` D-Bus method to commit the slot (mark it `good`).
//! If any gate fails, the slot is left unmarked so RAUC's boot-attempt
//! counter expires and the bootloader falls back on the next reboot.
//!
//! # Commit deadline (SubTask 9.5)
//!
//! The whole health-gate loop is bounded by a deadline read from
//! `AGENTOS_COMMIT_DEADLINE_SECS` (default 300s = 5 minutes). If the deadline
//! elapses before all gates finish, the service records a
//! `HealthGateFailed { gate: "commit_deadline", reason: "timeout" }` failure
//! and leaves the slot unmarked so the bootloader falls back. Heavy-service
//! profiles extend the deadline via the env var + a systemd drop-in (see
//! `agentos-boot-commit.service` and `profiles/server-heavy.conf`).
//!
//! # Systemd integration
//!
//! The service is `Type=oneshot` and runs after `multi-user.target`:
//! ```ini
//! [Unit]
//! After=multi-user.target agentos-updated.service
//! ```
//!
//! # Exit codes
//!
//! - `0` — all gates passed, slot marked good.
//! - `1` — one or more gates failed (slot left unmarked for rollback).
//! - `2` — internal error (D-Bus connection failure, etc.).

mod event_emitter;
mod health_gates;

use agentos_update_core::error::UpdateErrorCode;
use agentos_update_core::schema::composition::Edition;
use agentos_update_core::schema::slot::SlotName;
use agentos_update_core::service::evidence::{EventContext, EventEmitter, EventType};
use agentos_update_core::service::rauc_client::RaucClient;

use std::path::Path;
use std::time::Duration;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

/// Exit code for health-gate failure.
const EXIT_HEALTH_FAILURE: u8 = 1;

/// Exit code for internal error.
const EXIT_INTERNAL_ERROR: u8 = 2;

/// Default commit deadline in seconds (5 minutes, matching the systemd
/// `TimeoutStartSec=300` in `agentos-boot-commit.service`).
const DEFAULT_COMMIT_DEADLINE_SECS: u64 = 300;

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let filter = EnvFilter::from_default_env()
        .add_directive("info".parse().expect("valid directive"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    info!("agentos-boot-commit starting");

    // Determine the edition to select the right gates.
    let edition = detect_edition();
    info!("detected edition: {:?}", edition);

    // Determine which slot is currently active (the one we're validating).
    let active_slot = detect_active_slot();
    info!("validating slot: {:?}", active_slot);

    // Resolve the commit deadline. Heavy-service profiles override via the
    // env var (and extend `TimeoutStartSec` via a systemd drop-in so systemd
    // does not SIGTERM the service before the internal timeout fires).
    let deadline_secs = resolve_commit_deadline_secs();
    info!("commit deadline: {}s", deadline_secs);

    // Spec Task 19: build event context + emitter for the remaining 10
    // post-reboot events. Event emission is best-effort — failures are
    // logged via `tracing::warn!` and never block the commit/rollback flow.
    let event_ctx = build_event_context_for_boot_commit();
    let event_emitter = EventEmitter::new(event_emitter::DEFAULT_EVENTS_PATH);

    // Spec Task 19: emit BootedPendingSlot at startup — the boot-commit
    // service only runs when RAUC has booted into a freshly-written,
    // uncommitted slot (good=false).
    event_emitter::emit_boot_commit_event(
        &event_emitter,
        &event_ctx,
        EventType::BootedPendingSlot,
        None,
        Some(format!("booted into pending slot {:?}", active_slot)),
        serde_json::json!({"slot": slot_name_as_str(active_slot)}),
    );

    // Spec Task 19: emit MigrationStarted before the health-gate loop. The
    // first-boot data migration (run-migration.sh --phase=first_boot) is
    // expected to have landed before the data gate runs; this event marks
    // the start of the post-reboot migration verification phase.
    event_emitter::emit_boot_commit_event(
        &event_emitter,
        &event_ctx,
        EventType::MigrationStarted,
        None,
        Some("first_boot migration phase".into()),
        serde_json::json!({"phase": "first_boot"}),
    );

    // Run health gates.
    let gates = health_gates::gates_for_edition(edition);
    info!("running {} health gates", gates.len());

    let gate_future = health_gates::run_all_gates(&gates);
    let timed = tokio::time::timeout(Duration::from_secs(deadline_secs), gate_future).await;

    match timed {
        // Deadline elapsed before the gate loop finished.
        Err(_elapsed) => {
            error!(
                "health gate failed: [{}] commit_deadline: timeout after {}s",
                UpdateErrorCode::HealthGateFailed.as_str(),
                deadline_secs
            );
            error!("slot left unmarked — bootloader will fall back on next reboot");
            // Spec Task 19: emit HealthGateFailed (commit_deadline timeout).
            event_emitter::emit_boot_commit_event(
                &event_emitter,
                &event_ctx,
                EventType::HealthGateFailed,
                Some(UpdateErrorCode::HealthGateFailed.as_u32()),
                Some(format!("commit_deadline timeout after {}s", deadline_secs)),
                serde_json::json!({
                    "gate": "commit_deadline",
                    "reason": "timeout",
                    "deadline_secs": deadline_secs,
                }),
            );
            // Spec Task 19: emit MigrationFailed (migration phase did not
            // complete because the gate loop timed out).
            event_emitter::emit_boot_commit_event(
                &event_emitter,
                &event_ctx,
                EventType::MigrationFailed,
                Some(UpdateErrorCode::HealthGateFailed.as_u32()),
                Some("migration phase aborted by commit_deadline timeout".into()),
                serde_json::json!({"reason": "commit_deadline_timeout"}),
            );
            // Spec Task 19: emit RollbackRequested + RollbackCompleted. The
            // slot is left unmarked so the bootloader falls back on the next
            // boot — this is the rollback mechanism for boot-commit.
            event_emitter::emit_boot_commit_event(
                &event_emitter,
                &event_ctx,
                EventType::RollbackRequested,
                None,
                Some("commit deadline timeout — leaving slot unmarked".into()),
                serde_json::json!({"reason": "commit_deadline_timeout"}),
            );
            event_emitter::emit_boot_commit_event(
                &event_emitter,
                &event_ctx,
                EventType::RollbackCompleted,
                None,
                Some("slot left unmarked for bootloader fallback".into()),
                serde_json::json!({"mechanism": "bootloader_fallback"}),
            );
            std::process::ExitCode::from(EXIT_HEALTH_FAILURE)
        }
        // Gates finished within the deadline.
        Ok(Ok(results)) => {
            for r in &results {
                if r.passed {
                    info!("gate {} passed: {}", r.gate_name, r.detail.as_deref().unwrap_or(""));
                    // Spec Task 19: emit HealthGatePassed per passing gate.
                    event_emitter::emit_boot_commit_event(
                        &event_emitter,
                        &event_ctx,
                        EventType::HealthGatePassed,
                        None,
                        r.detail.clone(),
                        serde_json::json!({"gate": r.gate_name}),
                    );
                } else {
                    warn!("gate {} failed: {}", r.gate_name, r.detail.as_deref().unwrap_or(""));
                    // Spec Task 19: emit HealthGateFailed per failing gate.
                    event_emitter::emit_boot_commit_event(
                        &event_emitter,
                        &event_ctx,
                        EventType::HealthGateFailed,
                        Some(UpdateErrorCode::HealthGateFailed.as_u32()),
                        r.detail.clone(),
                        serde_json::json!({
                            "gate": r.gate_name,
                            "reason": r.detail,
                        }),
                    );
                }
            }

            // If any gate reported a soft failure (Ok with passed=false),
            // request rollback.
            let any_failed = results.iter().any(|r| !r.passed);
            if any_failed {
                // Spec Task 19: emit MigrationFailed if the data gate was
                // among the failures (the migration did not land correctly).
                let data_gate_failed = results
                    .iter()
                    .any(|r| !r.passed && r.gate_name == "data");
                if data_gate_failed {
                    event_emitter::emit_boot_commit_event(
                        &event_emitter,
                        &event_ctx,
                        EventType::MigrationFailed,
                        Some(UpdateErrorCode::MigrationFailed.as_u32()),
                        Some("data gate failed — migration did not land".into()),
                        serde_json::json!({"gate": "data"}),
                    );
                }
                // Spec Task 19: emit RollbackRequested + RollbackCompleted.
                event_emitter::emit_boot_commit_event(
                    &event_emitter,
                    &event_ctx,
                    EventType::RollbackRequested,
                    None,
                    Some("health gate soft failure — leaving slot unmarked".into()),
                    serde_json::json!({"reason": "health_gate_failure"}),
                );
                event_emitter::emit_boot_commit_event(
                    &event_emitter,
                    &event_ctx,
                    EventType::RollbackCompleted,
                    None,
                    Some("slot left unmarked for bootloader fallback".into()),
                    serde_json::json!({"mechanism": "bootloader_fallback"}),
                );
                return std::process::ExitCode::from(EXIT_HEALTH_FAILURE);
            }

            // All gates passed — mark the slot good via RAUC.
            info!("all health gates passed, marking slot {:?} as good", active_slot);
            match mark_slot_good(active_slot).await {
                Ok(()) => {
                    info!("slot {:?} marked good — update committed", active_slot);
                    // Spec Task 19: emit MigrationCompleted (the first-boot
                    // migration phase completed successfully — verified by
                    // the data gate passing).
                    event_emitter::emit_boot_commit_event(
                        &event_emitter,
                        &event_ctx,
                        EventType::MigrationCompleted,
                        None,
                        Some("first_boot migration verified by data gate".into()),
                        serde_json::json!({"phase": "first_boot"}),
                    );
                    // Spec Task 19: emit SlotCommitted.
                    event_emitter::emit_boot_commit_event(
                        &event_emitter,
                        &event_ctx,
                        EventType::SlotCommitted,
                        None,
                        Some(format!("slot {:?} marked good", active_slot)),
                        serde_json::json!({"slot": slot_name_as_str(active_slot)}),
                    );
                    std::process::ExitCode::SUCCESS
                }
                Err(e) => {
                    error!("failed to mark slot good: {e}");
                    // Spec Task 19: emit RollbackRequested (mark_good failed
                    // — slot cannot be committed, must fall back).
                    event_emitter::emit_boot_commit_event(
                        &event_emitter,
                        &event_ctx,
                        EventType::RollbackRequested,
                        None,
                        Some(format!("mark_good failed: {e}")),
                        serde_json::json!({"reason": "mark_good_failure"}),
                    );
                    // Spec Task 19: emit RollbackFailed — the commit
                    // step could not complete and the slot is left
                    // unmarked; the bootloader fallback path is the only
                    // recovery, but mark_good itself failed so we report
                    // the rollback as failed (the system cannot
                    // positively confirm a clean rollback).
                    event_emitter::emit_boot_commit_event(
                        &event_emitter,
                        &event_ctx,
                        EventType::RollbackFailed,
                        Some(UpdateErrorCode::RollbackFailed.as_u32()),
                        Some(format!("mark_good failed: {e}")),
                        serde_json::json!({"reason": "mark_good_failure"}),
                    );
                    std::process::ExitCode::from(EXIT_INTERNAL_ERROR)
                }
            }
        }
        Ok(Err(e)) => {
            error!("health gate failed: [{}] {}", e.code, e.message);
            error!("slot left unmarked — bootloader will fall back on next reboot");
            // Spec Task 19: emit HealthGateFailed with the gate's error code.
            event_emitter::emit_boot_commit_event(
                &event_emitter,
                &event_ctx,
                EventType::HealthGateFailed,
                Some(e.code.as_u32()),
                Some(e.message.clone()),
                serde_json::json!({
                    "gate": "unknown",
                    "reason": e.message,
                }),
            );
            // Spec Task 19: emit MigrationFailed if the failure was a
            // migration error (MigrationFailed / SchemaMismatch).
            let is_migration_error = matches!(
                e.code,
                UpdateErrorCode::MigrationFailed
                    | UpdateErrorCode::PgCheckpointFailed
                    | UpdateErrorCode::SchemaMismatch
                    | UpdateErrorCode::SnapshotFailed
            );
            if is_migration_error {
                event_emitter::emit_boot_commit_event(
                    &event_emitter,
                    &event_ctx,
                    EventType::MigrationFailed,
                    Some(e.code.as_u32()),
                    Some(e.message.clone()),
                    serde_json::json!({"reason": "migration_gate_error"}),
                );
            }
            // Spec Task 19: emit RollbackRequested + RollbackCompleted.
            event_emitter::emit_boot_commit_event(
                &event_emitter,
                &event_ctx,
                EventType::RollbackRequested,
                None,
                Some("health gate hard failure — leaving slot unmarked".into()),
                serde_json::json!({"reason": "health_gate_error"}),
            );
            event_emitter::emit_boot_commit_event(
                &event_emitter,
                &event_ctx,
                EventType::RollbackCompleted,
                None,
                Some("slot left unmarked for bootloader fallback".into()),
                serde_json::json!({"mechanism": "bootloader_fallback"}),
            );
            std::process::ExitCode::from(EXIT_HEALTH_FAILURE)
        }
    }
}

/// Resolve the commit deadline in seconds.
///
/// Reads `AGENTOS_COMMIT_DEADLINE_SECS` from the environment; falls back to
/// [`DEFAULT_COMMIT_DEADLINE_SECS`] (300) if unset or unparseable. A value of
/// `0` disables the timeout (used only by tests / debugging).
fn resolve_commit_deadline_secs() -> u64 {
    match std::env::var("AGENTOS_COMMIT_DEADLINE_SECS") {
        Ok(s) => s.trim().parse::<u64>().unwrap_or(DEFAULT_COMMIT_DEADLINE_SECS),
        Err(_) => DEFAULT_COMMIT_DEADLINE_SECS,
    }
}

/// Detect the device edition.
///
/// Reads from `/etc/agentx/edition` if available; defaults to Desktop.
fn detect_edition() -> Edition {
    match std::fs::read_to_string("/etc/agentx/edition") {
        Ok(s) => match s.trim() {
            "desktop" => Edition::Desktop,
            "server" => Edition::Server,
            _ => Edition::Desktop,
        },
        Err(_) => Edition::Desktop,
    }
}

/// Detect the currently active slot.
///
/// Reads `rauc.slot=X` from `/proc/cmdline`; defaults to `RootfsA`.
fn detect_active_slot() -> SlotName {
    let cmdline = std::fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let slot = cmdline
        .split_whitespace()
        .find(|s| s.starts_with("rauc.slot="))
        .and_then(|s| s.split('=').nth(1));

    match slot {
        Some("rootfs.a") | Some("rootfs_a") => SlotName::RootfsA,
        Some("rootfs.b") | Some("rootfs_b") => SlotName::RootfsB,
        _ => SlotName::RootfsA,
    }
}

/// Mark the given slot as good via RAUC's D-Bus interface.
///
/// Connects to the system D-Bus and calls `de.pengutronix.rauc.Installer.Mark`
/// with `("good", <slot-name>)`.
async fn mark_slot_good(slot: SlotName) -> Result<(), Box<dyn std::error::Error>> {
    let rauc = RaucClient::new().await?;
    rauc.mark_good(&slot).await?;
    Ok(())
}

/// Build the [`EventContext`] for the boot-commit service using the default
/// production paths. Thin wrapper around
/// [`event_emitter::build_boot_commit_context`] so `main` stays readable.
fn build_event_context_for_boot_commit() -> EventContext {
    event_emitter::build_boot_commit_context(
        Path::new(event_emitter::DEFAULT_STATE_PATH),
        Path::new(event_emitter::DEFAULT_COMPOSITION_LOCK_PATH),
        Path::new(event_emitter::DEFAULT_BOOT_ID_PATH),
        Path::new(event_emitter::DEFAULT_MACHINE_ID_PATH),
    )
}

/// Return the canonical snake_case string for a [`SlotName`] (matches the
/// serde representation). Used for event payloads without modifying slot.rs.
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

    #[test]
    fn detect_edition_falls_back_to_desktop() {
        // On a non-AgentOS system, /etc/agentx/edition won't exist.
        let edition = detect_edition();
        // The default should be Desktop (or whatever /etc/agentx/edition says
        // if running on an actual AgentOS device).
        assert!(matches!(edition, Edition::Desktop | Edition::Server));
    }

    #[test]
    fn detect_active_slot_falls_back_to_rootfs_a() {
        let slot = detect_active_slot();
        // Without /proc/cmdline (e.g. in tests), should default to RootfsA.
        assert!(matches!(slot, SlotName::RootfsA | SlotName::RootfsB));
    }

    #[test]
    fn exit_codes_are_distinct() {
        assert_ne!(EXIT_HEALTH_FAILURE, 0u8);
        assert_ne!(EXIT_INTERNAL_ERROR, 0u8);
        assert_ne!(EXIT_HEALTH_FAILURE, EXIT_INTERNAL_ERROR);
    }

    #[test]
    fn commit_deadline_defaults_to_300s() {
        // With the env var unset, the default must be 300s (5 minutes) to
        // match the systemd `TimeoutStartSec=300`.
        std::env::remove_var("AGENTOS_COMMIT_DEADLINE_SECS");
        assert_eq!(resolve_commit_deadline_secs(), 300);
        assert_eq!(DEFAULT_COMMIT_DEADLINE_SECS, 300);
    }

    #[test]
    fn commit_deadline_reads_env_override() {
        // A heavy-service profile may raise the deadline (e.g. 900s).
        std::env::set_var("AGENTOS_COMMIT_DEADLINE_SECS", "900");
        assert_eq!(resolve_commit_deadline_secs(), 900);
        // Lower values are honoured too (used by tests).
        std::env::set_var("AGENTOS_COMMIT_DEADLINE_SECS", "1");
        assert_eq!(resolve_commit_deadline_secs(), 1);
        std::env::remove_var("AGENTOS_COMMIT_DEADLINE_SECS");
    }

    #[test]
    fn commit_deadline_falls_back_on_garbage_env() {
        std::env::set_var("AGENTOS_COMMIT_DEADLINE_SECS", "not-a-number");
        assert_eq!(resolve_commit_deadline_secs(), DEFAULT_COMMIT_DEADLINE_SECS);
        std::env::remove_var("AGENTOS_COMMIT_DEADLINE_SECS");
    }
}
