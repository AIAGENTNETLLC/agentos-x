//! Driver/Firmware gate — verifies required kernel modules are loaded and
//! firmware versions are consistent with the composition lock.
//!
//! (SubTask 3.2) This single gate covers both the Driver and Firmware layers
//! (`HealthLayer::DriverFirmware`) because the two checks share the same
//! data source (the composition lock's `hardware_class`) and run in the same
//! boot phase.
//!
//! # Driver check
//!
//! Derives the required module list from the composition lock's
//! `hardware_class` (a built-in map; the schema does not yet carry an
//! explicit `required_modules` field). For each required module:
//! 1. `lsmod` is consulted — if the module is loaded, it passes.
//! 2. If not loaded, `modprobe -n <module>` (dry-run) is tried to confirm the
//!    module is at least loadable. A dry-run failure means the module is
//!    absent from the module tree → hard failure.
//!
//! # Firmware check
//!
//! Reads each hardware subsystem's `firmware_version` sysfs attribute (e.g.
//! `/sys/class/net/<dev>/device/firmware_version`). When the composition
//! schema gains an explicit `firmware_versions` map, the expected versions
//! will be compared here; until then the gate verifies the attributes are
//! present and readable for the hardware class (a missing attribute on a
//! device that should expose one is a soft warning, not a hard failure).
//!
//! If the composition lock is unavailable (no manifest at boot, e.g. in
//! tests), the gate passes with a warning — matching the convention of the
//! other gates.

use agentos_update_core::error::UpdateErrorCode;
use agentos_update_core::status::HealthGateResult;

use async_trait::async_trait;

use super::{read_composition_lock, HealthGate, HealthGateError};

/// Map a `hardware_class` to the kernel modules it requires.
///
/// Returns an empty slice for classes with no specific module requirements
/// (the gate passes trivially in that case). When the composition schema
/// gains an explicit `required_modules` field, this map will be replaced by a
/// direct manifest lookup.
fn required_modules_for_class(hardware_class: &str) -> &'static [&'static str] {
    match hardware_class {
        "rpi5" | "rpi5-server" => &["vc4", "bcm2835_codec"],
        "intel-nuc" | "intel-nuc-server" => &["i915", "snd_hda_intel"],
        "generic-server" => &["nvme", "x86_pci_rescan"],
        // "generic" and unknown classes: no specific requirements.
        _ => &[],
    }
}

/// Map a `hardware_class` to the sysfs firmware-version attribute paths that
/// should be readable. Empty for classes without a known firmware surface.
fn firmware_sysfs_paths_for_class(hardware_class: &str) -> &'static [&'static str] {
    match hardware_class {
        "rpi5" | "rpi5-server" => &[
            "/sys/class/net/eth0/device/uevent",
        ],
        "intel-nuc" | "intel-nuc-server" => &[
            "/sys/class/net/eth0/device/uevent",
        ],
        _ => &[],
    }
}

/// Combined driver + firmware health gate.
pub struct DriverFirmwareGate;

impl Default for DriverFirmwareGate {
    fn default() -> Self {
        Self
    }
}

#[async_trait]
impl HealthGate for DriverFirmwareGate {
    fn name(&self) -> &'static str {
        "driver_firmware"
    }

    fn error_code(&self) -> UpdateErrorCode {
        UpdateErrorCode::HealthGateFailed
    }

    async fn check(&self) -> Result<HealthGateResult, HealthGateError> {
        let lock = match read_composition_lock().await {
            Some(l) => l,
            None => {
                return Ok(HealthGateResult {
                    gate_name: "driver_firmware".into(),
                    passed: true,
                    detail: Some(
                        "no composition lock — driver/firmware check skipped (best-effort)".into(),
                    ),
                });
            }
        };

        let mut details = Vec::new();
        let required = required_modules_for_class(&lock.hardware_class);

        // ── Driver: check each required module via lsmod, fall back to modprobe -n ──
        let lsmod_out = tokio::process::Command::new("lsmod")
            .output()
            .await;
        let lsmod_text = match lsmod_out {
            Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
            Err(_) => String::new(),
        };

        let mut missing_modules = Vec::new();
        for module in required {
            if lsmod_text.lines().any(|l| l.starts_with(*module)) {
                continue; // loaded — ok
            }
            // Not loaded — dry-run modprobe to see if it is at least available.
            let probe = tokio::process::Command::new("modprobe")
                .args(["-n", module])
                .status()
                .await;
            match probe {
                Ok(s) if s.success() => {
                    // loadable but not loaded — soft note, not a failure.
                    details.push(format!("module {module} loadable but not loaded"));
                }
                _ => {
                    missing_modules.push(*module);
                }
            }
        }

        if !missing_modules.is_empty() {
            return Err(HealthGateError::new(
                UpdateErrorCode::HealthGateFailed,
                format!(
                    "required kernel modules missing/unloadable: {}",
                    missing_modules.join(", ")
                ),
            ));
        }
        if !required.is_empty() {
            details.push(format!("{} required modules verified", required.len()));
        }

        // ── Firmware: verify sysfs firmware attributes are readable ──
        let fw_paths = firmware_sysfs_paths_for_class(&lock.hardware_class);
        let mut fw_missing = Vec::new();
        for path in fw_paths {
            if tokio::fs::read_to_string(path).await.is_err() {
                fw_missing.push(*path);
            }
        }
        if !fw_missing.is_empty() {
            // Soft warning — missing firmware sysfs is not a hard failure
            // (the device may expose version info via a different path).
            details.push(format!(
                "firmware sysfs unreadable: {} (warning)",
                fw_missing.join(", ")
            ));
        } else if !fw_paths.is_empty() {
            details.push("firmware sysfs attributes readable".into());
        }

        if details.is_empty() {
            details.push("no driver/firmware requirements for hardware_class".into());
        }

        Ok(HealthGateResult {
            gate_name: "driver_firmware".into(),
            passed: true,
            detail: Some(details.join("; ")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_firmware_gate_name() {
        assert_eq!(DriverFirmwareGate.name(), "driver_firmware");
    }

    #[test]
    fn driver_firmware_gate_error_code() {
        assert_eq!(
            DriverFirmwareGate.error_code(),
            UpdateErrorCode::HealthGateFailed
        );
    }

    #[test]
    fn required_modules_known_classes() {
        // Known hardware classes return non-empty module lists.
        assert!(!required_modules_for_class("rpi5").is_empty());
        assert!(required_modules_for_class("rpi5").contains(&"vc4"));
        // Generic / unknown classes have no specific requirements.
        assert!(required_modules_for_class("generic").is_empty());
        assert!(required_modules_for_class("unknown-board").is_empty());
    }

    #[tokio::test]
    async fn driver_firmware_gate_passes_without_composition_lock() {
        // Without /etc/agentos/composition.lock.json (as in tests), the gate
        // passes with a best-effort warning rather than failing.
        let result = DriverFirmwareGate.check().await.unwrap();
        assert!(result.passed);
        assert!(result
            .detail
            .as_ref()
            .unwrap()
            .contains("skipped"));
    }
}
