//! Update gate — verifies the update daemon and RAUC slot state are healthy.
//!
//! (SubTask 3.4) Checks:
//! 1. `agentos-updated.service` is active.
//! 2. `agentos-updated --status` is readable (D-Bus reachable).
//! 3. RAUC slot status (`rauc status --output-format=json`) shows the current
//!    slot as booted/active.
//! 4. The current slot's version string is non-empty.
//! 5. `boot.attempts.remaining` for the booted slot is > 0 (i.e. the slot has
//!    not been marked bad / exhausted by the bootloader).
//!
//! # Version comparison note
//!
//! The spec calls for comparing the current slot's version against the
//! manifest's `version` field. The `BundleManifest` schema does not yet carry
//! a top-level `version` string, so this gate verifies the slot version is
//! non-empty and records it. When a `version` field is added to the schema,
//! the comparison will be wired in here.
//!
//! `HealthLayer::Update`.

use agentos_update_core::error::UpdateErrorCode;
use agentos_update_core::status::HealthGateResult;

use async_trait::async_trait;

use super::{HealthGate, HealthGateError};

/// Update / RAUC state validation gate.
pub struct UpdateGate;

impl Default for UpdateGate {
    fn default() -> Self {
        Self
    }
}

#[async_trait]
impl HealthGate for UpdateGate {
    fn name(&self) -> &'static str {
        "update"
    }

    fn error_code(&self) -> UpdateErrorCode {
        UpdateErrorCode::HealthGateFailed
    }

    async fn check(&self) -> Result<HealthGateResult, HealthGateError> {
        let mut details = Vec::new();

        // 1. agentos-updated.service active.
        let updated_active = tokio::process::Command::new("systemctl")
            .args(["is-active", "--quiet", "agentos-updated.service"])
            .status()
            .await;
        match updated_active {
            Ok(s) if s.success() => details.push("agentos-updated active".into()),
            _ => {
                // Not a hard failure if systemd is absent (best-effort), but
                // if systemd IS present and the unit is not active, fail.
                if which("systemctl").await {
                    return Err(HealthGateError::new(
                        UpdateErrorCode::HealthGateFailed,
                        "agentos-updated.service not active",
                    ));
                }
                details.push("systemctl unavailable — agentos-updated not checked".into());
            }
        }

        // 2. agentos-updated --status readable (D-Bus reachable).
        let status_cmd = tokio::process::Command::new("agentos-updated")
            .arg("--status")
            .output()
            .await;
        match status_cmd {
            Ok(o) if o.status.success() => {
                let out = String::from_utf8_lossy(&o.stdout);
                if !out.trim().is_empty() {
                    details.push("agentos-updated --status readable".into());
                } else {
                    details.push("agentos-updated --status empty (warning)".into());
                }
            }
            Ok(o) => {
                // Non-zero exit — D-Bus may not be ready. Soft warning.
                details.push(format!(
                    "agentos-updated --status exited {} (warning)",
                    o.status.code().unwrap_or(-1)
                ));
            }
            Err(_) => {
                // Binary not found — skip (best-effort).
                details.push("agentos-updated binary not found (warning)".into());
            }
        }

        // 3-5. RAUC slot status.
        match rauc_status_json().await {
            Ok(json) => {
                let booted = find_booted_slot(&json);
                match booted {
                    Some(slot) => {
                        details.push(format!("rauc booted slot: {}", slot.name));
                        // 4. Version non-empty.
                        if slot.version.is_empty() {
                            return Err(HealthGateError::new(
                                UpdateErrorCode::HealthGateFailed,
                                "booted slot has empty version",
                            ));
                        }
                        details.push(format!("slot version: {}", slot.version));
                        // 5. boot_attempts_remaining > 0.
                        if slot.boot_attempts_remaining == 0 {
                            return Err(HealthGateError::new(
                                UpdateErrorCode::HealthGateFailed,
                                "booted slot has 0 boot attempts remaining (marked bad?)",
                            ));
                        }
                        details.push(format!(
                            "boot attempts remaining: {}",
                            slot.boot_attempts_remaining
                        ));
                    }
                    None => {
                        details.push("rauc status: no booted slot found (warning)".into());
                    }
                }
            }
            Err(_) => {
                // rauc CLI unavailable — fall back to /proc/cmdline slot check.
                let cmdline = tokio::fs::read_to_string("/proc/cmdline").await.unwrap_or_default();
                let slot = cmdline
                    .split_whitespace()
                    .find(|s| s.starts_with("rauc.slot="))
                    .and_then(|s| s.split('=').nth(1));
                match slot {
                    Some(s) => details.push(format!("rauc CLI unavailable; cmdline slot={s}")),
                    None => details.push("rauc status unavailable and no cmdline slot".into()),
                }
            }
        }

        Ok(HealthGateResult {
            gate_name: "update".into(),
            passed: true,
            detail: Some(details.join("; ")),
        })
    }
}

/// Parsed booted-slot info from `rauc status --output-format=json`.
struct BootedSlot {
    name: String,
    version: String,
    boot_attempts_remaining: u32,
}

/// Run `rauc status --output-format=json` and parse the output.
async fn rauc_status_json() -> Result<serde_json::Value, HealthGateError> {
    let out = tokio::process::Command::new("rauc")
        .args(["status", "--output-format=json"])
        .output()
        .await
        .map_err(|e| {
            HealthGateError::new(
                UpdateErrorCode::HealthGateFailed,
                format!("rauc status invocation failed: {e}"),
            )
        })?;
    if !out.status.success() {
        return Err(HealthGateError::new(
            UpdateErrorCode::HealthGateFailed,
            format!("rauc status exited {}", out.status.code().unwrap_or(-1)),
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| {
        HealthGateError::new(
            UpdateErrorCode::HealthGateFailed,
            format!("cannot parse rauc status JSON: {e}"),
        )
    })
}

/// Walk the RAUC status JSON to find the booted slot.
///
/// RAUC's JSON shape: `{ "slots": [ { "slot": "rootfs.a", "state": "booted", "bundle": { "version": "..." }, "boot-status": { "remaining-attempts": 3 } } ] }`
/// We tolerate shape drift by walking the JSON generically.
fn find_booted_slot(json: &serde_json::Value) -> Option<BootedSlot> {
    let slots = json.get("slots")?.as_array()?;
    for entry in slots {
        // Each entry is { "slot": "<name>", "state": "<state>", ... } OR a
        // nested { "<name>": { "state": ... } } depending on RAUC version.
        let (name, obj) = if let Some(name) = entry.get("slot").and_then(|v| v.as_str()) {
            (name.to_string(), entry)
        } else {
            // Try the nested form: a single-key object.
            let obj = entry.as_object()?;
            if obj.len() != 1 {
                continue;
            }
            let (k, v) = obj.iter().next()?;
            (k.clone(), v)
        };

        let state = obj
            .get("state")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if state != "booted" && state != "active" {
            continue;
        }

        let version = obj
            .get("bundle")
            .and_then(|b| b.get("version"))
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();

        let attempts = obj
            .get("boot-status")
            .and_then(|bs| bs.get("remaining-attempts"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;

        return Some(BootedSlot {
            name,
            version,
            boot_attempts_remaining: attempts,
        });
    }
    None
}

/// Best-effort `which` — returns true if the binary is on PATH.
async fn which(binary: &str) -> bool {
    tokio::process::Command::new("which")
        .arg(binary)
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_gate_name() {
        assert_eq!(UpdateGate.name(), "update");
    }

    #[test]
    fn update_gate_error_code() {
        assert_eq!(UpdateGate.error_code(), UpdateErrorCode::HealthGateFailed);
    }

    #[test]
    fn find_booted_slot_parses_rauc_json() {
        // RAUC JSON shape (simplified).
        let json: serde_json::Value = serde_json::json!({
            "slots": [
                {
                    "slot": "rootfs.a",
                    "state": "booted",
                    "bundle": { "version": "1.2.3" },
                    "boot-status": { "remaining-attempts": 3 }
                },
                {
                    "slot": "rootfs.b",
                    "state": "inactive",
                    "bundle": { "version": "1.1.0" },
                    "boot-status": { "remaining-attempts": 3 }
                }
            ]
        });
        let booted = find_booted_slot(&json).expect("booted slot must be found");
        assert_eq!(booted.name, "rootfs.a");
        assert_eq!(booted.version, "1.2.3");
        assert_eq!(booted.boot_attempts_remaining, 3);
    }

    #[test]
    fn find_booted_slot_returns_none_when_not_booted() {
        let json: serde_json::Value = serde_json::json!({
            "slots": [
                { "slot": "rootfs.a", "state": "inactive" }
            ]
        });
        assert!(find_booted_slot(&json).is_none());
    }
}
