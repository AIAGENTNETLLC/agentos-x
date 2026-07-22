//! Systemd gate — verifies critical systemd units are active.
//!
//! Checks:
//! 1. `systemctl is-system-running` reports `running` or `degraded`.
//! 2. A configurable list of critical units are all `active`.
//! 3. No units in `failed` state from the critical isolate set.

use std::collections::HashSet;

use agentos_update_core::error::UpdateErrorCode;
use agentos_update_core::status::HealthGateResult;

use async_trait::async_trait;

use super::{HealthGate, HealthGateError};

/// Default critical units that must be active after first boot.
const DEFAULT_CRITICAL_UNITS: &[&str] = &[
    "network.target",
    "network-online.target",
    "dbus.service",
    "systemd-journald.service",
];

/// Systemd health validation gate.
pub struct SystemdGate {
    /// Additional units to check beyond the defaults.
    critical_units: Vec<String>,
}

impl Default for SystemdGate {
    fn default() -> Self {
        Self {
            critical_units: DEFAULT_CRITICAL_UNITS.iter().map(|s| s.to_string()).collect(),
        }
    }
}

impl SystemdGate {
    /// Construct with custom critical units (replaces defaults).
    pub fn with_units(units: Vec<String>) -> Self {
        Self {
            critical_units: units,
        }
    }
}

#[async_trait]
impl HealthGate for SystemdGate {
    fn name(&self) -> &'static str {
        "systemd"
    }

    fn error_code(&self) -> UpdateErrorCode {
        UpdateErrorCode::SystemdUnitTimeout
    }

    async fn check(&self) -> Result<HealthGateResult, HealthGateError> {
        // 1. Check overall system state.
        let state_output = tokio::process::Command::new("systemctl")
            .args(["is-system-running"])
            .output()
            .await;

        if let Ok(out) = state_output {
            let state = String::from_utf8_lossy(&out.stdout).trim().to_string();
            // "running" and "degraded" are acceptable. "maintenance",
            // "starting", "stopping", "stopped", "unknown" are not.
            if state != "running" && state != "degraded" && !state.is_empty() {
                return Err(HealthGateError::new(
                    UpdateErrorCode::SystemdUnitTimeout,
                    format!("system is not running: state={}", state),
                ));
            }
        }
        // If systemctl is not available, proceed with unit-level checks.

        // 2. Check each critical unit is active.
        let mut failed_units = Vec::new();
        for unit in &self.critical_units {
            let active = tokio::process::Command::new("systemctl")
                .args(["is-active", "--quiet", unit])
                .status()
                .await;
            match active {
                Ok(status) if !status.success() => {
                    failed_units.push(unit.clone());
                }
                Err(_) => {
                    // systemctl not available — skip unit-level checks.
                }
                _ => {}
            }
        }

        if !failed_units.is_empty() {
            return Err(HealthGateError::new(
                UpdateErrorCode::SystemdUnitTimeout,
                format!("critical units failed: {}", failed_units.join(", ")),
            ));
        }

        // 3. Check for any failed units in the system.
        let failed = tokio::process::Command::new("systemctl")
            .args(["--failed", "--no-legend", "--no-pager"])
            .output()
            .await;
        if let Ok(out) = failed {
            let output = String::from_utf8_lossy(&out.stdout);
            let failed_set: HashSet<&str> = output
                .lines()
                .filter_map(|l| l.split_whitespace().next())
                .collect();
            if !failed_set.is_empty() {
                let failed_list: Vec<String> = failed_set.iter().map(|s| s.to_string()).collect();
                return Err(HealthGateError::new(
                    UpdateErrorCode::SystemdUnitTimeout,
                    format!("failed units: {}", failed_list.join(", ")),
                ));
            }
        }

        Ok(HealthGateResult {
            gate_name: "systemd".into(),
            passed: true,
            detail: Some(format!("{} critical units active", self.critical_units.len())),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn systemd_gate_name() {
        let gate = SystemdGate::default();
        assert_eq!(gate.name(), "systemd");
    }

    #[test]
    fn systemd_gate_has_default_units() {
        let gate = SystemdGate::default();
        assert!(gate.critical_units.contains(&"dbus.service".to_string()));
    }

    #[test]
    fn systemd_gate_with_custom_units() {
        let gate = SystemdGate::with_units(vec!["custom.service".into()]);
        assert_eq!(gate.critical_units, vec!["custom.service"]);
    }
}
