//! First-boot health gates for the AgentOS X boot-commit service.
//!
//! Each gate validates one vertical slice of system health after the system
//! boots into a new A/B slot. If all gates pass, the slot is marked `good`
//! via RAUC's D-Bus `Mark` method. If any gate fails, the slot is left
//! unmarked so RAUC's boot-attempt counter expires and the bootloader falls
//! back to the previous slot on the next reboot.
//!
//! # Gate taxonomy
//!
//! | Gate | Layer | What it checks |
//! |------|-------|----------------|
//! | `boot` | Boot | Slot booted successfully, bootloader reports the expected slot. |
//! | `kernel` | Kernel | Kernel cmdline, digest, initramfs digest, no panics. |
//! | `driver_firmware` | DriverFirmware | Required kernel modules loaded, firmware versions match. |
//! | `rootfs` | Rootfs | Rootfs mount opts, version stamp, dm-verity, os-release. |
//! | `update` | Update | `agentos-updated` active, RAUC slot status, boot attempts. |
//! | `systemd` | Systemd | Critical units reached `active`, no failed units in `isolate` set. |
//! | `data` | Data | Data schema is at the expected version, migration completed. |
//! | `agentx` | AgentX | `agentx` binary, digest, API `/health`, self-check. |
//! | `security` | Security | Secure Boot status, trust store integrity, audit chain appended. |
//! | `desktop` | Desktop | (Desktop only) Display manager, Control Center, System UI, Talk/IM, notifications. |
//! | `server` | Server | (Server only) Network, PostgreSQL, AgentX API, audit chain, remote mgmt. |
//!
//! Gates are `async` and `Send + Sync` so the boot-commit service can run
//! them concurrently (where independent) via `tokio::join!`.

pub mod agentx;
pub mod boot;
pub mod data;
pub mod desktop;
pub mod driver_firmware;
pub mod kernel;
pub mod rootfs;
pub mod security;
pub mod server;
pub mod systemd;
pub mod update;

use agentos_update_core::error::UpdateErrorCode;
use agentos_update_core::schema::composition::{CompositionLock, Edition};
use agentos_update_core::status::HealthGateResult;

use async_trait::async_trait;

/// Canonical path to the composition lock available at boot time.
///
/// The boot-commit service reads this to compare digests / versions against
/// the running system. Gates treat its absence as a soft skip (best-effort),
/// matching the convention of the existing gates.
pub const COMPOSITION_LOCK_PATH: &str = "/etc/agentos/composition.lock.json";

/// Best-effort read of the composition lock from [`COMPOSITION_LOCK_PATH`].
///
/// Returns `None` if the file is absent or unparseable. Callers (gates) treat
/// `None` as "no manifest available — skip digest comparison, pass with a
/// warning", which keeps the gate non-blocking in test / dev environments.
pub async fn read_composition_lock() -> Option<CompositionLock> {
    let content = tokio::fs::read_to_string(COMPOSITION_LOCK_PATH).await.ok()?;
    serde_json::from_str(&content).ok()
}

/// Trait implemented by each health gate.
///
/// Gates are stateless; they read system state at check time. The
/// [`HealthGate::check`] method is `async` because gates may need to wait
/// for systemd units, D-Bus responses, or network checks.
#[async_trait]
pub trait HealthGate: Send + Sync {
    /// Human-readable gate name (e.g. `"boot"`, `"kernel"`).
    fn name(&self) -> &'static str;

    /// Error code used if this gate fails.
    fn error_code(&self) -> UpdateErrorCode;

    /// Run the health check.
    async fn check(&self) -> Result<HealthGateResult, HealthGateError>;
}

/// Error returned by a health gate on failure.
#[derive(Debug, Clone)]
pub struct HealthGateError {
    pub code: UpdateErrorCode,
    pub message: String,
}

impl HealthGateError {
    pub fn new(code: UpdateErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for HealthGateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for HealthGateError {}

/// Select which gates to run based on the device edition.
///
/// Desktop edition runs the `desktop` gate (display manager); server edition
/// runs the `server` gate (reverse proxy + SSH). All editions run the nine
/// common gates: boot, kernel, driver_firmware, rootfs, update, systemd,
/// data, agentx, security.
pub fn gates_for_edition(edition: Edition) -> Vec<Box<dyn HealthGate>> {
    let common: Vec<Box<dyn HealthGate>> = vec![
        Box::new(boot::BootGate),
        Box::new(kernel::KernelGate),
        Box::new(driver_firmware::DriverFirmwareGate::default()),
        Box::new(rootfs::RootfsGate::default()),
        Box::new(update::UpdateGate::default()),
        Box::new(systemd::SystemdGate::default()),
        Box::new(data::DataGate::default()),
        Box::new(agentx::AgentxGate::default()),
        Box::new(security::SecurityGate::default()),
    ];

    match edition {
        Edition::Desktop => {
            let mut gates = common;
            gates.push(Box::new(desktop::DesktopGate::default()));
            gates
        }
        Edition::Server => {
            let mut gates = common;
            gates.push(Box::new(server::ServerGate::default()));
            gates
        }
    }
}

/// Run all gates sequentially and collect results.
///
/// Returns `Ok(all_results)` if all gates passed, or
/// `Err(first_failure)` on the first failure. Each result (pass or fail)
/// is included in the returned vector so the caller can log the full
/// picture even when a gate fails.
pub async fn run_all_gates(
    gates: &[Box<dyn HealthGate>],
) -> Result<Vec<HealthGateResult>, HealthGateError> {
    let mut results = Vec::with_capacity(gates.len());
    for gate in gates {
        let result = match gate.check().await {
            Ok(r) => r,
            Err(e) => {
                let failed = HealthGateResult {
                    gate_name: gate.name().to_string(),
                    passed: false,
                    detail: Some(e.message.clone()),
                };
                results.push(failed);
                return Err(e);
            }
        };
        results.push(result);
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct AlwaysOkGate;
    struct AlwaysFailGate;

    #[async_trait]
    impl HealthGate for AlwaysOkGate {
        fn name(&self) -> &'static str {
            "always-ok"
        }
        fn error_code(&self) -> UpdateErrorCode {
            UpdateErrorCode::Ok
        }
        async fn check(&self) -> Result<HealthGateResult, HealthGateError> {
            Ok(HealthGateResult {
                gate_name: "always-ok".into(),
                passed: true,
                detail: None,
            })
        }
    }

    #[async_trait]
    impl HealthGate for AlwaysFailGate {
        fn name(&self) -> &'static str {
            "always-fail"
        }
        fn error_code(&self) -> UpdateErrorCode {
            UpdateErrorCode::HealthGateFailed
        }
        async fn check(&self) -> Result<HealthGateResult, HealthGateError> {
            Err(HealthGateError::new(
                UpdateErrorCode::HealthGateFailed,
                "gate intentionally failed",
            ))
        }
    }

    #[tokio::test]
    async fn run_all_gates_all_pass() {
        let gates: Vec<Box<dyn HealthGate>> = vec![Box::new(AlwaysOkGate), Box::new(AlwaysOkGate)];
        let results = run_all_gates(&gates).await.unwrap();
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|r| r.passed));
    }

    #[tokio::test]
    async fn run_all_gates_stops_on_first_failure() {
        let gates: Vec<Box<dyn HealthGate>> = vec![
            Box::new(AlwaysOkGate),
            Box::new(AlwaysFailGate),
            Box::new(AlwaysOkGate),
        ];
        let err = run_all_gates(&gates).await.unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::HealthGateFailed);
    }

    #[test]
    fn gates_for_desktop_edition_includes_desktop_gate() {
        let gates = gates_for_edition(Edition::Desktop);
        let names: Vec<&str> = gates.iter().map(|g| g.name()).collect();
        assert!(names.contains(&"desktop"));
        assert!(!names.contains(&"server"));
        // Common gates should all be present.
        assert!(names.contains(&"boot"));
        assert!(names.contains(&"kernel"));
        assert!(names.contains(&"driver_firmware"));
        assert!(names.contains(&"rootfs"));
        assert!(names.contains(&"update"));
        assert!(names.contains(&"systemd"));
        assert!(names.contains(&"data"));
        assert!(names.contains(&"agentx"));
        assert!(names.contains(&"security"));
        // Ordering: driver_firmware / rootfs / update sit between kernel and systemd.
        let kernel_idx = names.iter().position(|n| *n == "kernel").unwrap();
        let df_idx = names.iter().position(|n| *n == "driver_firmware").unwrap();
        let rootfs_idx = names.iter().position(|n| *n == "rootfs").unwrap();
        let update_idx = names.iter().position(|n| *n == "update").unwrap();
        let systemd_idx = names.iter().position(|n| *n == "systemd").unwrap();
        assert!(kernel_idx < df_idx);
        assert!(df_idx < rootfs_idx);
        assert!(rootfs_idx < update_idx);
        assert!(update_idx < systemd_idx);
    }

    #[test]
    fn gates_for_server_edition_includes_server_gate() {
        let gates = gates_for_edition(Edition::Server);
        let names: Vec<&str> = gates.iter().map(|g| g.name()).collect();
        assert!(names.contains(&"server"));
        assert!(!names.contains(&"desktop"));
        // New common gates are present on Server too.
        assert!(names.contains(&"driver_firmware"));
        assert!(names.contains(&"rootfs"));
        assert!(names.contains(&"update"));
    }
}
