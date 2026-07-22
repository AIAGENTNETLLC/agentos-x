//! Desktop gate — verifies the desktop session, Control Center, System UI,
//! Talk/IM, and notification surface are healthy.
//!
//! (SubTask 3.6) Checks, in order:
//! 1. Display manager service (default: `display-manager.service`) is active,
//!    OR an X11/Wayland socket exists as a fallback.
//! 2. Control Center binary (`/opt/agentos-control-center/bin/agentos-control-center`)
//!    is executable. If a build-id stamp is present (`/opt/agentos-control-center/share/build-id`),
//!    cross-check it against `composition_lock.control_center_build_id`.
//! 3. System UI: GNOME Shell is running (`pgrep gnome-shell`), OR the
//!    `/usr/share/agentos-x/web/` System UI asset directory exists.
//! 4. Talk/IM: `/usr/share/agentos-x/web/talk.html` (or `/opt/agentx/web/talk.html`)
//!    is present — its absence means the IM subsystem was not installed.
//! 5. Desktop notification surface: `notify-send` is on PATH, OR the D-Bus
//!    `org.freedesktop.Notifications` service is reachable via `gdbus call`
//!    (best-effort — soft warning if neither is available).
//!
//! This gate only runs on Desktop edition. Hard failures use
//! `UiHealthFailed`; soft warnings are recorded in the detail string.

use agentos_update_core::error::UpdateErrorCode;
use agentos_update_core::status::HealthGateResult;

use async_trait::async_trait;

use super::{read_composition_lock, HealthGate, HealthGateError};

/// Default display manager systemd unit.
const DEFAULT_DISPLAY_MANAGER: &str = "display-manager.service";

/// Default Control Center binary path (matches `vendor/agentos-control-center` install prefix).
const DEFAULT_CC_PATH: &str = "/opt/agentos-control-center/bin/agentos-control-center";

/// Optional Control Center build-id stamp (written by the L1 payload builder).
const DEFAULT_CC_BUILD_ID_PATH: &str = "/opt/agentos-control-center/share/build-id";

/// System UI asset directory.
const SYSTEM_UI_DIR: &str = "/usr/share/agentos-x/web";

/// Talk/IM HTML entry points (checked in order).
const TALK_HTML_PATHS: &[&str] = &[
    "/usr/share/agentos-x/web/talk.html",
    "/opt/agentx/web/talk.html",
];

/// Desktop health validation gate.
pub struct DesktopGate {
    display_manager: String,
    cc_path: String,
    cc_build_id_path: String,
}

impl Default for DesktopGate {
    fn default() -> Self {
        Self {
            display_manager: DEFAULT_DISPLAY_MANAGER.to_string(),
            cc_path: DEFAULT_CC_PATH.to_string(),
            cc_build_id_path: DEFAULT_CC_BUILD_ID_PATH.to_string(),
        }
    }
}

impl DesktopGate {
    /// Construct with a custom display manager unit name.
    pub fn with_display_manager(unit: impl Into<String>) -> Self {
        Self {
            display_manager: unit.into(),
            cc_path: DEFAULT_CC_PATH.to_string(),
            cc_build_id_path: DEFAULT_CC_BUILD_ID_PATH.to_string(),
        }
    }
}

#[async_trait]
impl HealthGate for DesktopGate {
    fn name(&self) -> &'static str {
        "desktop"
    }

    fn error_code(&self) -> UpdateErrorCode {
        UpdateErrorCode::UiHealthFailed
    }

    async fn check(&self) -> Result<HealthGateResult, HealthGateError> {
        let mut details = Vec::new();

        // 1. Display manager active OR X11/Wayland socket fallback.
        let dm_status = tokio::process::Command::new("systemctl")
            .args(["is-active", "--quiet", &self.display_manager])
            .status()
            .await;

        let dm_active = matches!(dm_status, Ok(s) if s.success());
        if dm_active {
            details.push(format!("display manager {} active", self.display_manager));
        } else {
            // Fallback: check X11 or Wayland socket.
            let x11 = tokio::fs::metadata("/tmp/.X11-unix").await.is_ok();
            let wayland = tokio::fs::metadata("/run/user/1000/wayland-0").await.is_ok();
            if !x11 && !wayland {
                return Err(HealthGateError::new(
                    UpdateErrorCode::UiHealthFailed,
                    format!(
                        "display manager {} not active and no X11/Wayland socket found",
                        self.display_manager
                    ),
                ));
            }
            details.push("display manager inactive; X11/Wayland socket present".into());
        }

        // 2. Control Center binary present + build-id cross-check.
        match tokio::fs::metadata(&self.cc_path).await {
            Ok(m) if m.permissions().mode() & 0o111 != 0 => {
                details.push("control center binary executable".into());
            }
            Ok(_) => {
                return Err(HealthGateError::new(
                    UpdateErrorCode::UiHealthFailed,
                    format!("control center binary not executable: {}", self.cc_path),
                ));
            }
            Err(_) => {
                return Err(HealthGateError::new(
                    UpdateErrorCode::UiHealthFailed,
                    format!("control center binary not found: {}", self.cc_path),
                ));
            }
        }

        // Optional build-id stamp cross-check.
        let stamp = tokio::fs::read_to_string(&self.cc_build_id_path).await;
        if let Ok(s) = &stamp {
            let s = s.trim();
            if !s.is_empty() {
                if let Some(lock) = read_composition_lock().await {
                    if s == lock.control_center_build_id {
                        details.push(format!("control center build-id matches lock ({s})"));
                    } else {
                        // Hard failure: build-id mismatch means the installed
                        // Control Center is not what the manifest pinned.
                        return Err(HealthGateError::new(
                            UpdateErrorCode::UiHealthFailed,
                            format!(
                                "control center build-id mismatch: installed={s} lock={}",
                                lock.control_center_build_id
                            ),
                        ));
                    }
                } else {
                    details.push(format!("control center build-id={s} (no lock to compare)"));
                }
            }
        }
        // No stamp file → soft skip (older CC builds may not write one).

        // 3. System UI: GNOME Shell running OR asset dir present.
        let gnome_running = tokio::process::Command::new("pgrep")
            .arg("gnome-shell")
            .output()
            .await
            .map(|o| o.status.success())
            .unwrap_or(false);
        if gnome_running {
            details.push("gnome-shell running".into());
        } else if tokio::fs::metadata(SYSTEM_UI_DIR).await.is_ok() {
            details.push(format!("system-ui asset dir present ({SYSTEM_UI_DIR})"));
        } else {
            // Soft warning — headless test bench or a stripped install.
            details.push("system-ui: gnome-shell not running and asset dir absent (warning)".into());
        }

        // 4. Talk/IM HTML entry point.
        let mut talk_found = None;
        for path in TALK_HTML_PATHS {
            if tokio::fs::metadata(path).await.is_ok() {
                talk_found = Some(*path);
                break;
            }
        }
        match talk_found {
            Some(p) => details.push(format!("talk/IM entry present ({p})")),
            None => {
                return Err(HealthGateError::new(
                    UpdateErrorCode::UiHealthFailed,
                    "talk/IM entry not found (expected /usr/share/agentos-x/web/talk.html or /opt/agentx/web/talk.html)",
                ));
            }
        }

        // 5. Desktop notification surface. `notify-send` on PATH, OR the
        //    D-Bus org.freedesktop.Notifications service reachable via
        //    `gdbus call`. Best-effort — soft warning if neither is available.
        let notify_send = tokio::process::Command::new("which")
            .arg("notify-send")
            .output()
            .await
            .map(|o| o.status.success())
            .unwrap_or(false);
        if notify_send {
            details.push("notify-send available".into());
        } else {
            // Fall back to a D-Bus introspection call.
            let gdbus = tokio::process::Command::new("gdbus")
                .args([
                    "call",
                    "--session",
                    "--dest",
                    "org.freedesktop.Notifications",
                    "--object-path",
                    "/org/freedesktop/Notifications",
                    "--method",
                    "org.freedesktop.DBus.Peer.Ping",
                ])
                .output()
                .await;
            match gdbus {
                Ok(o) if o.status.success() => {
                    details.push("D-Bus Notifications reachable".into());
                }
                _ => {
                    // No notification surface — not a hard failure on a
                    // headless bench, but worth flagging.
                    details.push(
                        "no notification surface (notify-send + gdbus both unavailable) (warning)"
                            .into(),
                    );
                }
            }
        }

        Ok(HealthGateResult {
            gate_name: "desktop".into(),
            passed: true,
            detail: Some(details.join("; ")),
        })
    }
}

// Local helper: std::os::unix::fs::PermissionsExt is needed to inspect the
// executable bit on Unix. Pulled in via a trait import at use-site.
use std::os::unix::fs::PermissionsExt;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_gate_name() {
        assert_eq!(DesktopGate::default().name(), "desktop");
    }

    #[test]
    fn desktop_gate_error_code() {
        assert_eq!(
            DesktopGate::default().error_code(),
            UpdateErrorCode::UiHealthFailed
        );
    }

    #[test]
    fn desktop_gate_custom_dm() {
        let gate = DesktopGate::with_display_manager("gdm.service");
        assert_eq!(gate.display_manager, "gdm.service");
        // Custom-DM constructor preserves default CC paths.
        assert_eq!(gate.cc_path, DEFAULT_CC_PATH);
        assert_eq!(gate.cc_build_id_path, DEFAULT_CC_BUILD_ID_PATH);
    }

    #[test]
    fn desktop_gate_default_paths_exposed() {
        // Sanity: the constants are the documented install paths. A change
        // here must be intentional and reflected in the vendor install
        // scripts.
        assert_eq!(DEFAULT_CC_PATH, "/opt/agentos-control-center/bin/agentos-control-center");
        assert!(TALK_HTML_PATHS.contains(&"/usr/share/agentos-x/web/talk.html"));
    }
}
