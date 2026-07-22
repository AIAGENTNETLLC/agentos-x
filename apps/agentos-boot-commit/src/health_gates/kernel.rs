//! Kernel gate — verifies kernel boot health.
//!
//! Checks:
//! 1. No kernel panic in the boot log (dmesg / journalctl).
//! 2. Root filesystem mounted successfully.
//! 3. Kernel version matches the expected composition lock kernel version.
//! 4. (SubTask 3.1) `/proc/cmdline` `rauc.slot=X` is present and recorded.
//! 5. (SubTask 3.1) Kernel digest stamp (`/boot/agentos/kernel-<ver>.digest`
//!    or `/proc/kernel_signature`) read and recorded (best-effort — the
//!    composition schema does not yet carry a `kernel_digest` field, so the
//!    stamp is recorded for diagnostics; the manifest-side comparison will be
//!    wired in when the schema gains the field).
//! 6. (SubTask 3.1) Initramfs digest: the initrd file referenced by
//!    `/proc/cmdline` (or `/boot/initrd.img-<kernel_ver>`) is sha256-hashed
//!    via `sha256sum` and compared against `composition_lock.initramfs_digest`.
//! 7. (SubTask 3.1) Critical kernel_cmdline parameters: `root=` MUST be
//!    present (hard failure if absent); `quiet`/`loglevel=`/`debug` should be
//!    present (warning if absent). Manifest-side `kernel_cmdline` field
//!    comparison is skipped — the schema does not yet carry the field.
//!
//! Data sources:
//! - `journalctl -b -k` — current boot's kernel messages.
//! - `/proc/version` — running kernel version string.
//! - `/proc/cmdline` — kernel command line.
//! - `/boot/agentos/kernel-<ver>.digest` — optional kernel digest stamp.
//! - `sha256sum` — used to compute the initrd file's digest.

use agentos_update_core::error::UpdateErrorCode;
use agentos_update_core::status::HealthGateResult;

use async_trait::async_trait;

use super::{read_composition_lock, HealthGate, HealthGateError};

/// Kernel health validation gate.
pub struct KernelGate;

#[async_trait]
impl HealthGate for KernelGate {
    fn name(&self) -> &'static str {
        "kernel"
    }

    fn error_code(&self) -> UpdateErrorCode {
        UpdateErrorCode::KernelPanic
    }

    async fn check(&self) -> Result<HealthGateResult, HealthGateError> {
        let mut details = Vec::new();

        // 1. Check /proc/version exists and is readable.
        let proc_version = tokio::fs::read_to_string("/proc/version")
            .await
            .map_err(|e| {
                HealthGateError::new(
                    UpdateErrorCode::KernelPanic,
                    format!("cannot read /proc/version: {e}"),
                )
            })?;
        let kernel_ver = extract_kernel_version(&proc_version);
        details.push(format!("kernel {kernel_ver} booted"));

        // 2. Check journalctl for kernel panics in the current boot.
        let journal = tokio::process::Command::new("journalctl")
            .args(["-b", "-k", "--no-pager", "-p", "err"])
            .output()
            .await;

        if let Ok(out) = journal {
            let stderr = String::from_utf8_lossy(&out.stdout);
            if stderr.contains("Kernel panic") || stderr.contains("not syncing") {
                return Err(HealthGateError::new(
                    UpdateErrorCode::KernelPanic,
                    format!("kernel panic detected in journal: {}", stderr.trim()),
                ));
            }
        }
        // If journalctl is not available (e.g. in a container), skip the
        // panic check — the /proc/version read above is sufficient evidence
        // that the kernel booted.

        // 3. Check that rootfs is mounted (not initramfs).
        let mounts = tokio::fs::read_to_string("/proc/mounts")
            .await
            .unwrap_or_default();
        if !mounts.contains(" / ") {
            return Err(HealthGateError::new(
                UpdateErrorCode::InitramfsMountFailed,
                "root filesystem not mounted at / (still in initramfs?)",
            ));
        }

        // 4. (SubTask 3.1) Parse /proc/cmdline for rauc.slot and key params.
        let cmdline = tokio::fs::read_to_string("/proc/cmdline")
            .await
            .unwrap_or_default();

        if let Some(slot) = parse_cmdline_field(&cmdline, "rauc.slot") {
            details.push(format!("cmdline rauc.slot={slot}"));
        } else {
            details.push("cmdline rauc.slot: not set".into());
        }

        // Critical kernel_cmdline parameter: root= MUST be present.
        if !cmdline.split_whitespace().any(|s| s.starts_with("root=")) {
            return Err(HealthGateError::new(
                UpdateErrorCode::KernelPanic,
                "kernel cmdline missing required root= parameter",
            ));
        }
        // Logging level: quiet / loglevel= / debug should be present. Soft
        // warning when absent — production builds may use different logging.
        let has_log_level = cmdline
            .split_whitespace()
            .any(|s| s == "quiet" || s.starts_with("loglevel=") || s == "debug");
        if has_log_level {
            details.push("cmdline: log level set".into());
        } else {
            details.push("cmdline: no quiet/loglevel/debug (warning)".into());
        }

        // 5-7. Composition-lock-driven comparisons (best-effort when absent).
        let lock = match read_composition_lock().await {
            Some(l) => l,
            None => {
                details.push(
                    "no composition lock — digest comparisons skipped (best-effort)".into(),
                );
                return Ok(HealthGateResult {
                    gate_name: "kernel".into(),
                    passed: true,
                    detail: Some(details.join("; ")),
                });
            }
        };

        // 5. Kernel version comparison. `composition_lock.kernel` is a version
        //    string (not a digest — the spec's `kernel.digest` field does not
        //    exist in the current schema). Mismatch is a soft warning because
        //    the booted kernel may carry a distro suffix absent from the lock.
        if !kernel_ver.is_empty() && kernel_ver != lock.kernel {
            details.push(format!(
                "kernel version mismatch: booted={kernel_ver} lock={} (warning)",
                lock.kernel
            ));
        } else {
            details.push(format!("kernel version matches lock: {}", lock.kernel));
        }

        // 6. Kernel digest stamp (best-effort). The schema has no
        //    `kernel_digest` field; we read /boot/agentos/kernel-<ver>.digest
        //    (or /proc/kernel_signature) if present and record it for
        //    diagnostics. When the schema gains a kernel_digest field, the
        //    comparison goes here.
        let digest_path = format!("/boot/agentos/kernel-{kernel_ver}.digest");
        let alt_digest = "/proc/kernel_signature";
        // Sequential fall-back: closures can't `.await`, so we match first.
        let digest_read = match tokio::fs::read_to_string(&digest_path).await {
            Ok(s) => Ok(s),
            Err(_) => tokio::fs::read_to_string(alt_digest).await,
        };
        match digest_read {
            Ok(d) => {
                let d = d.trim();
                if d.is_empty() {
                    details.push("kernel digest stamp empty (warning)".into());
                } else {
                    // Truncate for readability — full stamp is in the journal.
                    let shown = &d[..d.len().min(16)];
                    details.push(format!("kernel digest stamp: {shown}"));
                }
            }
            Err(_) => {
                details.push("kernel digest stamp not found (best-effort skip)".into());
            }
        }

        // 7. Initramfs digest. Parse /proc/cmdline for initrd= / initramfs=
        //    path; fall back to /boot/initrd.img-<kernel_ver>. If found,
        //    compute sha256 via `sha256sum` and compare with
        //    composition_lock.initramfs_digest (format: "sha256:<hex>").
        let initrd_path = parse_cmdline_field(&cmdline, "initrd")
            .or_else(|| parse_cmdline_field(&cmdline, "initramfs"))
            .or_else(|| {
                if !kernel_ver.is_empty() {
                    Some(format!("/boot/initrd.img-{kernel_ver}"))
                } else {
                    None
                }
            });

        match initrd_path {
            Some(path) => match compute_sha256(&path).await {
                Ok(hex) => {
                    let computed = format!("sha256:{hex}");
                    if computed == lock.initramfs_digest {
                        details.push("initramfs digest matches lock".into());
                    } else {
                        // Hard failure: initramfs digest mismatch means the
                        // running initramfs is not what the manifest pinned —
                        // could be a partial update, tampered image, or an
                        // unintended rollback to an older initramfs.
                        return Err(HealthGateError::new(
                            UpdateErrorCode::KernelPanic,
                            format!(
                                "initramfs digest mismatch: computed={computed} lock={}",
                                lock.initramfs_digest
                            ),
                        ));
                    }
                }
                Err(_) => {
                    // Could not compute (file missing, sha256sum absent).
                    details.push(format!(
                        "initramfs digest not computed for {path} (best-effort skip)"
                    ));
                }
            },
            None => {
                details.push("initramfs path not found in cmdline (best-effort skip)".into());
            }
        }

        Ok(HealthGateResult {
            gate_name: "kernel".into(),
            passed: true,
            detail: Some(details.join("; ")),
        })
    }
}

/// Extract the kernel version (3rd whitespace-separated field) from
/// `/proc/version`. Returns `"unknown"` if the format is unexpected.
///
/// `/proc/version` format:
/// `Linux version <kernel-version> (<builder>) (<compiler>) #<build>`
fn extract_kernel_version(proc_version: &str) -> &str {
    proc_version.split_whitespace().nth(2).unwrap_or("unknown")
}

/// Parse a `key=value` field from a kernel cmdline string.
///
/// Returns the value (without the `key=` prefix) if the field is present,
/// or `None` if not found. Strips surrounding double-quotes from the value
/// (e.g. `key="value"` → `value`).
fn parse_cmdline_field(cmdline: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    for token in cmdline.split_whitespace() {
        if let Some(rest) = token.strip_prefix(&prefix) {
            let v = rest.trim_matches('"');
            return Some(v.to_string());
        }
    }
    None
}

/// Compute the sha256 hex digest of a file using the `sha256sum` shell
/// command. Returns the lowercase hex string (no `sha256:` prefix) on
/// success. Returns `Err(())` if the binary is absent, the file is missing,
/// or `sha256sum` exits non-zero.
async fn compute_sha256(path: &str) -> Result<String, ()> {
    let out = tokio::process::Command::new("sha256sum")
        .arg(path)
        .output()
        .await
        .map_err(|_| ())?;
    if !out.status.success() {
        return Err(());
    }
    let s = String::from_utf8_lossy(&out.stdout);
    // sha256sum output: "<64-hex>  <path>"
    s.split_whitespace()
        .next()
        .map(|h| h.to_lowercase())
        .ok_or(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_gate_name() {
        assert_eq!(KernelGate.name(), "kernel");
    }

    #[test]
    fn kernel_gate_error_code() {
        assert_eq!(KernelGate.error_code(), UpdateErrorCode::KernelPanic);
    }

    #[test]
    fn parse_cmdline_field_extracts_rauc_slot_and_root() {
        let cmdline =
            "BOOT_IMAGE=/vmlinuz-6.1.0 root=UUID=abc-123 ro rauc.slot=rootfs.a quiet loglevel=4";
        assert_eq!(
            parse_cmdline_field(cmdline, "rauc.slot").as_deref(),
            Some("rootfs.a")
        );
        assert_eq!(
            parse_cmdline_field(cmdline, "root").as_deref(),
            Some("UUID=abc-123")
        );
        // Missing field returns None.
        assert_eq!(parse_cmdline_field(cmdline, "initrd"), None);
        // Quoted value is unquoted.
        let quoted = r#"root="UUID=abc-def" rauc.slot=rootfs.b"#;
        assert_eq!(
            parse_cmdline_field(quoted, "root").as_deref(),
            Some("UUID=abc-def")
        );
    }

    #[test]
    fn extract_kernel_version_returns_third_field() {
        // /proc/version format: "Linux version <kernel> (<who>) (<compiler>)"
        let pv = "Linux version 6.1.0-agentos (builder@host) (gcc 12.1.0) #1 SMP";
        assert_eq!(extract_kernel_version(pv), "6.1.0-agentos");
        // Empty / single-field strings return "unknown".
        assert_eq!(extract_kernel_version(""), "unknown");
        assert_eq!(extract_kernel_version("Linux"), "unknown");
        assert_eq!(extract_kernel_version("Linux version"), "unknown");
    }
}
