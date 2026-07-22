//! AgentX gate — verifies the agentx binary, digest, API health, and self-check.
//!
//! (SubTask 3.5) Checks, in order:
//! 1. `agentx --version` runs and returns a version string.
//! 2. Binary digest: `sha256sum` of the agentx binary is compared against
//!    `composition_lock.agentx_digest` (format: `sha256:<hex>`). Hard failure
//!    on mismatch — a digest mismatch means the running binary is not what
//!    the manifest pinned (partial update, tampered image, or rollback).
//! 3. API `/health` endpoint responds 2xx (via `curl` to the configured
//!    port; default `127.0.0.1:18086`, matching `apps/agentx-api`).
//! 4. Self-check: `agentx --self-check` (best-effort — soft warning if the
//!    subcommand is unsupported or exits non-zero without indicating a hard
//!    failure; the subcommand surface is still evolving).
//!
//! If the agentx binary is not found at the expected path, the gate fails
//! with `AgentxHealthFailed`. If the composition lock is unavailable, the
//! digest comparison is skipped (best-effort) and the gate proceeds with the
//! version, API, and self-check checks.

use agentos_update_core::error::UpdateErrorCode;
use agentos_update_core::status::HealthGateResult;

use async_trait::async_trait;

use super::{read_composition_lock, HealthGate, HealthGateError};

/// Default agentx binary path.
const DEFAULT_AGENTX_PATH: &str = "/usr/local/bin/agentx";

/// Default agentx-api bind address (matches `apps/agentx-api` default).
const DEFAULT_API_HEALTH_URL: &str = "http://127.0.0.1:18086/health";

/// AgentX health validation gate.
pub struct AgentxGate {
    binary_path: String,
    /// API `/health` URL. Override for non-default ports / TLS.
    api_health_url: String,
}

impl Default for AgentxGate {
    fn default() -> Self {
        Self {
            binary_path: DEFAULT_AGENTX_PATH.to_string(),
            api_health_url: DEFAULT_API_HEALTH_URL.to_string(),
        }
    }
}

impl AgentxGate {
    /// Construct with a custom binary path.
    pub fn with_path(path: impl Into<String>) -> Self {
        Self {
            binary_path: path.into(),
            api_health_url: DEFAULT_API_HEALTH_URL.to_string(),
        }
    }

    /// Construct with a custom binary path and API health URL.
    pub fn with_path_and_url(path: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            binary_path: path.into(),
            api_health_url: url.into(),
        }
    }
}

#[async_trait]
impl HealthGate for AgentxGate {
    fn name(&self) -> &'static str {
        "agentx"
    }

    fn error_code(&self) -> UpdateErrorCode {
        UpdateErrorCode::AgentxHealthFailed
    }

    async fn check(&self) -> Result<HealthGateResult, HealthGateError> {
        let mut details = Vec::new();

        // 1. agentx --version runs.
        let output = tokio::process::Command::new(&self.binary_path)
            .arg("--version")
            .output()
            .await
            .map_err(|e| {
                HealthGateError::new(
                    UpdateErrorCode::AgentxHealthFailed,
                    format!("cannot execute {}: {e}", self.binary_path),
                )
            })?;

        if !output.status.success() {
            return Err(HealthGateError::new(
                UpdateErrorCode::AgentxHealthFailed,
                format!(
                    "agentx --version exited with {}",
                    output.status.code().unwrap_or(-1)
                ),
            ));
        }

        let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let version_short = version.split_whitespace().last().unwrap_or("unknown");
        details.push(format!("agentx {version_short}"));

        // 2. Binary digest comparison against composition_lock.agentx_digest.
        //    The composition lock pins the expected sha256; a mismatch means
        //    the running binary is not what the manifest pinned.
        let lock = read_composition_lock().await;
        if let Some(ref lock) = lock {
            match compute_sha256(&self.binary_path).await {
                Ok(hex) => {
                    let computed = format!("sha256:{hex}");
                    if computed == lock.agentx_digest {
                        details.push("binary digest matches lock".into());
                    } else {
                        return Err(HealthGateError::new(
                            UpdateErrorCode::AgentxHealthFailed,
                            format!(
                                "agentx binary digest mismatch: computed={computed} lock={}",
                                lock.agentx_digest
                            ),
                        ));
                    }
                }
                Err(_) => {
                    // sha256sum unavailable or binary unreadable — soft warning.
                    details.push("binary digest not computed (sha256sum unavailable?)".into());
                }
            }
        } else {
            details.push("no composition lock — digest comparison skipped (best-effort)".into());
        }

        // 3. API /health endpoint via curl. `curl -fsS --max-time 3` fails
        //    non-zero on connection refused, timeout, or HTTP >= 400.
        let curl = tokio::process::Command::new("curl")
            .args(["-fsS", "--max-time", "3", "-o", "/dev/null", "-w", "%{http_code}"])
            .arg(&self.api_health_url)
            .output()
            .await;

        match curl {
            Ok(o) if o.status.success() => {
                let code = String::from_utf8_lossy(&o.stdout).trim().to_string();
                details.push(format!("API /health HTTP {code}"));
            }
            Ok(o) => {
                // curl exited non-zero — connection refused, timeout, or
                // HTTP >= 400 (with -f). This is a hard failure: the API is
                // part of the AgentX runtime contract.
                let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
                return Err(HealthGateError::new(
                    UpdateErrorCode::AgentxHealthFailed,
                    format!(
                        "agentx API /health check failed (curl exit {}): {}",
                        o.status.code().unwrap_or(-1),
                        stderr
                    ),
                ));
            }
            Err(_) => {
                // curl binary not found — fall back to a TCP connect probe so
                // the gate still catches a listening API. Soft warning if the
                // TCP probe also fails (the device may use a Unix socket
                // instead of TCP).
                let mut reachable = false;
                if let Some((h, p)) = extract_host_port(&self.api_health_url) {
                    reachable = tcp_probe(h, p).await.unwrap_or(false);
                }
                if reachable {
                    details.push("API TCP port reachable (curl unavailable)".into());
                } else {
                    details.push(
                        "API health not verified (curl + TCP probe both unavailable)".into(),
                    );
                }
            }
        }

        // 4. Self-check: `agentx --self-check`. Best-effort — the subcommand
        //    surface is still evolving; an unrecognized-flag exit is a soft
        //    warning, not a hard failure.
        let self_check = tokio::process::Command::new(&self.binary_path)
            .arg("--self-check")
            .output()
            .await;
        match self_check {
            Ok(o) if o.status.success() => {
                details.push("self-check passed".into());
            }
            Ok(o) => {
                // Non-zero exit. Distinguish "unknown flag" (soft warning)
                // from "self-check failed" (hard failure) by inspecting
                // stderr — unknown-flag messages typically contain
                // "unrecognized" / "unknown" / "usage".
                let stderr = String::from_utf8_lossy(&o.stderr).to_lowercase();
                if stderr.contains("unrecognized")
                    || stderr.contains("unknown")
                    || stderr.contains("usage")
                    || stderr.contains("invalid option")
                {
                    details.push("self-check subcommand unsupported (warning)".into());
                } else {
                    return Err(HealthGateError::new(
                        UpdateErrorCode::AgentxHealthFailed,
                        format!(
                            "agentx --self-check failed (exit {}): {}",
                            o.status.code().unwrap_or(-1),
                            stderr.trim()
                        ),
                    ));
                }
            }
            Err(e) => {
                // Cannot re-invoke the binary — odd, since --version worked.
                details.push(format!("self-check invocation error (warning): {e}"));
            }
        }

        Ok(HealthGateResult {
            gate_name: "agentx".into(),
            passed: true,
            detail: Some(details.join("; ")),
        })
    }
}

/// Compute the sha256 hex digest of a file using the `sha256sum` shell
/// command. Returns the lowercase hex string (no `sha256:` prefix).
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
    s.split_whitespace()
        .next()
        .map(|h| h.to_lowercase())
        .ok_or(())
}

/// Extract `(host, port)` from a URL like `http://127.0.0.1:18086/health`.
/// Returns `None` if the URL is not parseable or lacks an explicit port.
fn extract_host_port(url: &str) -> Option<(&str, u16)> {
    // Strip scheme.
    let rest = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://"))?;
    // Take everything before the first '/' (path).
    let authority = rest.split('/').next()?;
    let (host, port) = authority.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    Some((host, port))
}

/// Best-effort TCP connect probe with a 2s timeout.
async fn tcp_probe(host: &str, port: u16) -> Result<bool, ()> {
    use std::time::Duration;
    use tokio::net::TcpStream;
    let addr = format!("{host}:{port}");
    match tokio::time::timeout(Duration::from_secs(2), TcpStream::connect(&addr)).await {
        Ok(Ok(_)) => Ok(true),
        _ => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agentx_gate_name() {
        assert_eq!(AgentxGate::default().name(), "agentx");
    }

    #[test]
    fn agentx_gate_error_code() {
        assert_eq!(
            AgentxGate::default().error_code(),
            UpdateErrorCode::AgentxHealthFailed
        );
    }

    #[test]
    fn agentx_gate_custom_path() {
        let gate = AgentxGate::with_path("/custom/agentx");
        assert_eq!(gate.binary_path, "/custom/agentx");
        // Default URL is preserved when only path is overridden.
        assert_eq!(gate.api_health_url, DEFAULT_API_HEALTH_URL);
    }

    #[test]
    fn agentx_gate_custom_path_and_url() {
        let gate = AgentxGate::with_path_and_url("/opt/agentx", "http://localhost:9999/healthz");
        assert_eq!(gate.binary_path, "/opt/agentx");
        assert_eq!(gate.api_health_url, "http://localhost:9999/healthz");
    }

    #[test]
    fn extract_host_port_parses_default_url() {
        let (host, port) = extract_host_port(DEFAULT_API_HEALTH_URL).expect("default url parses");
        assert_eq!(host, "127.0.0.1");
        assert_eq!(port, 18086);
    }

    #[test]
    fn extract_host_port_returns_none_without_port() {
        // No explicit port → None (we never infer a default scheme port).
        assert!(extract_host_port("http://localhost/health").is_none());
        // Garbage → None.
        assert!(extract_host_port("not-a-url").is_none());
        assert!(extract_host_port("").is_none());
    }
}
