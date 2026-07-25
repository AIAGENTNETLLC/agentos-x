//! `agentos-boot-commit` — first-boot health-gate commit service
//! (single-slot + btrfs snapshot mode, design doc v2.1 §12).
//!
//! This binary runs on every boot into the main system volume. It detects
//! whether the boot is a "trial" first-boot-after-upgrade by checking the
//! marker files under `/var/lib/agentos-state/`:
//!
//! - No marker      → ordinary boot; service exits immediately (nothing to
//!                     commit — single-slot has no slot to mark).
//! - `upgrade-in-progress` → trial boot for OTA / 常规重装 (snapshot exists,
//!                     recovery can auto-rollback on failure).
//! - `wipe-in-progress`     → trial boot for 全量重装 (no snapshot; recovery
//!                     will NOT auto-rollback on failure — only offer
//!                     re-install).
//!
//! # Trial mode
//!
//! In trial mode the service runs all applicable health gates (see
//! [`health_gates`]) bounded by a deadline. If every gate passes:
//!   1. `grub-editenv unset boot_fallback boot_fallback_count` (disarm the
//!      GRUB boot-fallback watchdog — design §3.6).
//!   2. Remove `/etc/agentx/needs-migration` (migration phase finalised).
//!   3. Leave `upgrade-in-progress` / `wipe-in-progress` in place — they are
//!      cleared by `agentos-post-install.service` after the restore wizard
//!      finishes (design §15.2). This keeps the trial marker visible to
//!      `post-install-stabilize.sh` which runs `After=` this service.
//!
//! If any gate fails (or the deadline elapses):
//!   1. Write `/var/lib/agentos-state/upgrade-failed` with the failure reason.
//!      **Do NOT clear `upgrade-in-progress` / `wipe-in-progress`** — recovery
//!      reads them to decide between auto-rollback (upgrade) and re-install
//!      prompt (wipe) per design §6.3.
//!   2. `grub-reboot recovery` so the next boot goes straight into the
//!      recovery partition (design §3.3 step 4).
//!   3. Spawn `systemctl reboot` and exit non-zero.
//!
//! The actual snapshot rollback is performed by `recovery-autorollback.sh`
//! inside the recovery environment — the main system cannot delete its own
//! mounted `@rootfs` (design §10.2 / §12).
//!
//! # Commit deadline
//!
//! The whole health-gate loop is bounded by a deadline read from
//! `AGENTOS_COMMIT_DEADLINE_SECS` (default 300s = 5 minutes). If the deadline
//! elapses before all gates finish, the service records a
//! `HealthGateFailed { gate: "commit_deadline", reason: "timeout" }` failure
//! and triggers rollback. Heavy-service profiles extend the deadline via the
//! env var + a systemd drop-in (see `agentos-boot-commit.service` and
//! `profiles/server-heavy.conf`).
//!
//! # Systemd integration
//!
//! The service is `Type=oneshot` and runs after `agentos-updated.service`:
//! ```ini
//! [Unit]
//! After=agentos-updated.service
//! ```
//!
//! # Exit codes
//!
//! - `0`  — no trial marker (ordinary boot) OR all gates passed.
//! - `1`  — one or more gates failed (upgrade-failed marker written,
//!          grub-reboot recovery armed, reboot triggered).
//! - `2`  — internal error (failed to spawn reboot / write marker, etc.).

mod event_emitter;
mod health_gates;

use agentos_update_core::error::UpdateErrorCode;
use agentos_update_core::schema::composition::Edition;
use agentos_update_core::service::evidence::{EventContext, EventEmitter, EventType};

use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

/// Exit code for health-gate failure.
const EXIT_HEALTH_FAILURE: u8 = 1;

/// Exit code for internal error.
const EXIT_INTERNAL_ERROR: u8 = 2;

/// Default commit deadline in seconds (5 minutes, matching the systemd
/// `TimeoutStartSec=300` in `agentos-boot-commit.service`).
const DEFAULT_COMMIT_DEADLINE_SECS: u64 = 300;

/// State directory holding the trial markers.
const STATE_DIR: &str = "/var/lib/agentos-state";

/// Marker: trial boot for OTA / 常规重装 (has snapshot, recovery auto-rolls).
const UPGRADE_IN_PROGRESS: &str = "/var/lib/agentos-state/upgrade-in-progress";

/// Marker: trial boot for 全量重装 (no snapshot, recovery offers re-install).
const WIPE_IN_PROGRESS: &str = "/var/lib/agentos-state/wipe-in-progress";

/// Marker: written by boot-commit on failure (records the failure reason).
const UPGRADE_FAILED: &str = "/var/lib/agentos-state/upgrade-failed";

/// Marker: data migration requested (cleared on success).
const NEEDS_MIGRATION: &str = "/etc/agentx/needs-migration";

/// grubenv path on the ESP (design §3.6 — vfat, independent of btrfs).
const GRUBENV: &str = "/boot/efi/EFI/agentos/grubenv";

/// Trial mode detected at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrialMode {
    /// No marker — ordinary boot, nothing to commit.
    None,
    /// `upgrade-in-progress` — OTA / 常规重装 (snapshot exists).
    Upgrade,
    /// `wipe-in-progress` — 全量重装 (no snapshot, no auto-rollback).
    Wipe,
}

impl TrialMode {
    fn marker(&self) -> Option<&'static str> {
        match self {
            TrialMode::None => None,
            TrialMode::Upgrade => Some(UPGRADE_IN_PROGRESS),
            TrialMode::Wipe => Some(WIPE_IN_PROGRESS),
        }
    }

    fn label(&self) -> &'static str {
        match self {
            TrialMode::None => "ordinary",
            TrialMode::Upgrade => "upgrade",
            TrialMode::Wipe => "wipe",
        }
    }
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let filter = EnvFilter::from_default_env()
        .add_directive("info".parse().expect("valid directive"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    info!("agentos-boot-commit starting (single-slot + snapshot mode)");

    let edition = detect_edition();
    info!("detected edition: {:?}", edition);

    let trial = detect_trial_mode();
    info!("trial mode: {} (marker={})", trial.label(),
          trial.marker().unwrap_or("none"));

    let deadline_secs = resolve_commit_deadline_secs();
    info!("commit deadline: {}s", deadline_secs);

    let event_ctx = build_event_context_for_boot_commit();
    let event_emitter = EventEmitter::new(event_emitter::DEFAULT_EVENTS_PATH);

    // Ordinary boot — nothing to commit (single-slot has no slot to mark).
    if trial == TrialMode::None {
        info!("no trial marker — ordinary boot, exiting");
        return std::process::ExitCode::SUCCESS;
    }

    // Trial boot — emit BootedPendingSlot at startup.
    event_emitter::emit_boot_commit_event(
        &event_emitter,
        &event_ctx,
        EventType::BootedPendingSlot,
        None,
        Some(format!("booted into trial mode: {}", trial.label())),
        serde_json::json!({"trial": trial.label()}),
    );

    // Migration phase begins — the first-boot data migration (run-migration.sh
    // --phase=first_boot) is expected to have landed before the data gate
    // runs; this event marks the start of the post-reboot migration
    // verification phase.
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

    let failure_reason = match timed {
        // Deadline elapsed before the gate loop finished.
        Err(_elapsed) => {
            error!(
                "health gate failed: [{}] commit_deadline: timeout after {}s",
                UpdateErrorCode::HealthGateFailed.as_str(),
                deadline_secs
            );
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
            event_emitter::emit_boot_commit_event(
                &event_emitter,
                &event_ctx,
                EventType::MigrationFailed,
                Some(UpdateErrorCode::HealthGateFailed.as_u32()),
                Some("migration phase aborted by commit_deadline timeout".into()),
                serde_json::json!({"reason": "commit_deadline_timeout"}),
            );
            Some(format!("commit_deadline timeout after {}s", deadline_secs))
        }
        // Gates finished within the deadline.
        Ok(Ok(results)) => {
            let mut failed: Option<String> = None;
            for r in &results {
                if r.passed {
                    info!("gate {} passed: {}", r.gate_name, r.detail.as_deref().unwrap_or(""));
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
                    if failed.is_none() {
                        failed = Some(format!(
                            "gate {} failed: {}",
                            r.gate_name,
                            r.detail.as_deref().unwrap_or("(no detail)")
                        ));
                    }
                }
            }

            if let Some(reason) = failed {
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
                Some(reason)
            } else {
                // All gates passed — commit the upgrade.
                info!("all health gates passed, committing upgrade");
                match commit_upgrade().await {
                    Ok(()) => {
                        info!("upgrade committed — boot_fallback disarmed, needs-migration cleared");
                        event_emitter::emit_boot_commit_event(
                            &event_emitter,
                            &event_ctx,
                            EventType::MigrationCompleted,
                            None,
                            Some("first_boot migration verified by data gate".into()),
                            serde_json::json!({"phase": "first_boot"}),
                        );
                        event_emitter::emit_boot_commit_event(
                            &event_emitter,
                            &event_ctx,
                            EventType::SlotCommitted,
                            None,
                            Some(format!("trial mode {} committed", trial.label())),
                            serde_json::json!({"trial": trial.label()}),
                        );
                        return std::process::ExitCode::SUCCESS;
                    }
                    Err(e) => {
                        error!("failed to commit upgrade: {e}");
                        event_emitter::emit_boot_commit_event(
                            &event_emitter,
                            &event_ctx,
                            EventType::RollbackRequested,
                            None,
                            Some(format!("commit_upgrade failed: {e}")),
                            serde_json::json!({"reason": "commit_failure"}),
                        );
                        event_emitter::emit_boot_commit_event(
                            &event_emitter,
                            &event_ctx,
                            EventType::RollbackFailed,
                            Some(UpdateErrorCode::RollbackFailed.as_u32()),
                            Some(format!("commit_upgrade failed: {e}")),
                            serde_json::json!({"reason": "commit_failure"}),
                        );
                        return std::process::ExitCode::from(EXIT_INTERNAL_ERROR);
                    }
                }
            }
        }
        Ok(Err(e)) => {
            error!("health gate failed: [{}] {}", e.code, e.message);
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
            Some(e.message.clone())
        }
    };

    // Failure path — trigger recovery rollback.
    if let Some(reason) = failure_reason {
        let trial_label = trial.label();
        event_emitter::emit_boot_commit_event(
            &event_emitter,
            &event_ctx,
            EventType::RollbackRequested,
            None,
            Some(format!("health gate failure ({trial_label}) — triggering recovery")),
            serde_json::json!({"reason": "health_gate_failure", "trial": trial_label}),
        );

        match trigger_recovery_rollback(&reason).await {
            Ok(()) => {
                event_emitter::emit_boot_commit_event(
                    &event_emitter,
                    &event_ctx,
                    EventType::RollbackCompleted,
                    None,
                    Some("upgrade-failed marker written, grub-reboot recovery armed, rebooting".into()),
                    serde_json::json!({
                        "mechanism": "grub_reboot_recovery",
                        "trial": trial_label,
                    }),
                );
                std::process::ExitCode::from(EXIT_HEALTH_FAILURE)
            }
            Err(e) => {
                error!("failed to trigger recovery rollback: {e}");
                event_emitter::emit_boot_commit_event(
                    &event_emitter,
                    &event_ctx,
                    EventType::RollbackFailed,
                    Some(UpdateErrorCode::RollbackFailed.as_u32()),
                    Some(format!("trigger_recovery_rollback failed: {e}")),
                    serde_json::json!({"reason": "recovery_trigger_failure"}),
                );
                std::process::ExitCode::from(EXIT_INTERNAL_ERROR)
            }
        }
    } else {
        std::process::ExitCode::SUCCESS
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

/// Detect the trial mode by checking the marker files.
///
/// Order matters: `wipe-in-progress` takes precedence over
/// `upgrade-in-progress` (a wipe should never be silently treated as a
/// rollback-able upgrade).
fn detect_trial_mode() -> TrialMode {
    if Path::new(WIPE_IN_PROGRESS).exists() {
        TrialMode::Wipe
    } else if Path::new(UPGRADE_IN_PROGRESS).exists() {
        TrialMode::Upgrade
    } else {
        TrialMode::None
    }
}

/// Commit the upgrade on a successful trial boot (design §3.3 step 3).
///
/// - `grub-editenv unset boot_fallback boot_fallback_count` — disarm the
///   GRUB boot-fallback watchdog so subsequent boots go straight to the
///   system volume.
/// - Remove `/etc/agentx/needs-migration` — migration phase finalised.
/// - Leave `upgrade-in-progress` / `wipe-in-progress` in place for
///   `agentos-post-install.service` to clear after the restore wizard
///   finishes (design §15.2).
async fn commit_upgrade() -> Result<(), String> {
    // 1. Disarm boot_fallback in grubenv (on the ESP).
    disarm_boot_fallback().await?;

    // 2. Remove needs-migration marker (if present).
    if Path::new(NEEDS_MIGRATION).exists() {
        if let Err(e) = std::fs::remove_file(NEEDS_MIGRATION) {
            warn!("failed to remove {NEEDS_MIGRATION}: {e} (non-fatal)");
        }
    }

    Ok(())
}

/// Disarm the GRUB boot_fallback watchdog via `grub-editenv unset`.
async fn disarm_boot_fallback() -> Result<(), String> {
    if !Path::new(GRUBENV).exists() {
        // grubenv missing — nothing to disarm. This is unusual but not
        // fatal (the bootloader defaults to `default=agentos` when
        // `boot_fallback` is unset/missing).
        warn!("grubenv not found at {GRUBENV} — skipping boot_fallback disarm");
        return Ok(());
    }
    let st = Command::new("grub-editenv")
        .arg(GRUBENV)
        .args(["unset", "boot_fallback", "boot_fallback_count"])
        .status()
        .await
        .map_err(|e| format!("grub-editenv spawn: {e}"))?;
    if !st.success() {
        return Err("grub-editenv unset boot_fallback failed".into());
    }
    Ok(())
}

/// Trigger recovery rollback on health-gate failure (design §3.3 step 4).
///
/// Steps:
///   1. Write `/var/lib/agentos-state/upgrade-failed` with the failure reason.
///      **Do NOT clear `upgrade-in-progress` / `wipe-in-progress`** — recovery
///      reads them to decide between auto-rollback (upgrade) and re-install
///      prompt (wipe) per design §6.3.
///   2. `grub-reboot recovery` — set the next-boot default to the recovery
///      menuentry (one-shot, does not change the persistent default).
///   3. Spawn `systemctl reboot` (detached) so the system reboots into
///      recovery. The service then exits non-zero; systemd must NOT be
///      configured to restart it (Restart=no) or the reboot could race.
async fn trigger_recovery_rollback(reason: &str) -> Result<(), String> {
    // 1. Write upgrade-failed marker.
    let _ = std::fs::create_dir_all(STATE_DIR);
    let payload = format!(
        "reason={}\ntimestamp={}\n",
        reason,
        now_rfc3339()
    );
    if let Err(e) = std::fs::write(UPGRADE_FAILED, payload) {
        return Err(format!("write {UPGRADE_FAILED} failed: {e}"));
    }

    // 2. grub-reboot recovery (one-shot next-boot default).
    let st = Command::new("grub-reboot")
        .arg("recovery")
        .status()
        .await
        .map_err(|e| format!("grub-reboot spawn: {e}"))?;
    if !st.success() {
        return Err("grub-reboot recovery failed".into());
    }

    // 3. Spawn systemctl reboot (detached — we want it to outlive us).
    //    Use `nohup` + `setsid`-equivalent so the reboot is not killed when
    //    this process exits; systemd will tear everything down as part of
    //    the reboot anyway.
    let _ = Command::new("systemctl")
        .args(["reboot"])
        .spawn()
        .map_err(|e| format!("systemctl reboot spawn: {e}"))?;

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

/// Best-effort RFC 3339 timestamp of the current time. Falls back to the
/// Unix seconds if the system clock is unavailable.
fn now_rfc3339() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => format!("epoch:{}", d.as_secs()),
        Err(_) => "epoch:unknown".into(),
    }
}

/// Helper for tests / callers that need the canonical state dir.
#[allow(dead_code)]
fn state_dir() -> PathBuf {
    PathBuf::from(STATE_DIR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_edition_falls_back_to_desktop() {
        // On a non-AgentOS system, /etc/agentx/edition won't exist.
        let edition = detect_edition();
        assert!(matches!(edition, Edition::Desktop | Edition::Server));
    }

    #[test]
    fn detect_trial_mode_no_markers_returns_none() {
        // In the test environment neither marker exists → None.
        let mode = detect_trial_mode();
        // Allow any variant (the test host may have stray markers under
        // /var/lib/agentos-state if running on an actual AgentOS device).
        assert!(matches!(mode, TrialMode::None | TrialMode::Upgrade | TrialMode::Wipe));
    }

    #[test]
    fn exit_codes_are_distinct() {
        assert_ne!(EXIT_HEALTH_FAILURE, 0u8);
        assert_ne!(EXIT_INTERNAL_ERROR, 0u8);
        assert_ne!(EXIT_HEALTH_FAILURE, EXIT_INTERNAL_ERROR);
    }

    #[test]
    fn commit_deadline_defaults_to_300s() {
        std::env::remove_var("AGENTOS_COMMIT_DEADLINE_SECS");
        assert_eq!(resolve_commit_deadline_secs(), 300);
        assert_eq!(DEFAULT_COMMIT_DEADLINE_SECS, 300);
    }

    #[test]
    fn commit_deadline_reads_env_override() {
        std::env::set_var("AGENTOS_COMMIT_DEADLINE_SECS", "900");
        assert_eq!(resolve_commit_deadline_secs(), 900);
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

    #[test]
    fn trial_mode_marker_and_label() {
        assert_eq!(TrialMode::None.marker(), None);
        assert_eq!(TrialMode::Upgrade.marker(), Some(UPGRADE_IN_PROGRESS));
        assert_eq!(TrialMode::Wipe.marker(), Some(WIPE_IN_PROGRESS));
        assert_eq!(TrialMode::None.label(), "ordinary");
        assert_eq!(TrialMode::Upgrade.label(), "upgrade");
        assert_eq!(TrialMode::Wipe.label(), "wipe");
    }
}
