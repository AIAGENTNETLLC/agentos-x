//! Server gate — verifies server-mode services are healthy.
//!
//! (SubTask 3.7) Checks, in order:
//! 1. SSH daemon (`sshd.service` or `ssh.service`) is active.
//! 2. Reverse proxy (`nginx.service` or `apache2.service`) is active, OR the
//!    device is a compute-only server without a web tier (soft note).
//! 3. Configured TCP ports are listening (default: 22, 80, 443).
//! 4. PostgreSQL ready: the embedded-PG unix socket dir
//!    (`/home/agentx/run/pg/`) exists and contains `.s.PGSQL.5432`, AND the
//!    data dir (`/home/agentx/data/pgvector-db/`) exists. If `pg_isready` is
//!    on PATH, it is invoked for a deeper readiness probe.
//! 5. AgentX/API `/health` endpoint responds 2xx (via `curl` to
//!    `http://127.0.0.1:18086/health`, matching `apps/agentx-api` default).
//! 6. Audit chain: `/var/lib/agentx/audit-chain.jsonl` exists AND is non-empty
//!    (the `security` gate checks existence; this gate cross-checks the chain
//!    has at least one entry for this boot's audit trail).
//! 7. Remote management callback: best-effort — if a systemd timer
//!    `agentos-remote-mgmt-callback.timer` exists and is active, record it;
//!    otherwise soft warning (the device may not be enrolled in remote mgmt).
//!
//! This gate only runs on Server edition.

use std::time::Duration;

use agentos_update_core::error::UpdateErrorCode;
use agentos_update_core::status::HealthGateResult;

use async_trait::async_trait;
use tokio::net::TcpStream;

use super::{HealthGate, HealthGateError};

/// Default ports to check on server edition.
const DEFAULT_PORTS: &[u16] = &[22, 80, 443];

/// Default agentx-api health URL (matches `apps/agentx-api` default bind).
const DEFAULT_API_HEALTH_URL: &str = "http://127.0.0.1:18086/health";

/// Default embedded-PG socket directory (under the agentx user's home).
const DEFAULT_PG_SOCKET_DIR: &str = "/home/agentx/run/pg";

/// Default embedded-PG data directory.
const DEFAULT_PG_DATA_DIR: &str = "/home/agentx/data/pgvector-db";

/// Default audit chain path (matches `security` gate).
const AUDIT_CHAIN_PATH: &str = "/var/lib/agentx/audit-chain.jsonl";

/// Default remote-management callback systemd timer.
const REMOTE_MGMT_TIMER: &str = "agentos-remote-mgmt-callback.timer";

/// Server health validation gate.
pub struct ServerGate {
    /// TCP ports that must be listening.
    ports: Vec<u16>,
    /// Additional systemd units to check (beyond sshd + nginx).
    extra_units: Vec<String>,
    /// AgentX-API health URL.
    api_health_url: String,
    /// Embedded-PG socket directory.
    pg_socket_dir: String,
    /// Embedded-PG data directory.
    pg_data_dir: String,
}

impl Default for ServerGate {
    fn default() -> Self {
        Self {
            ports: DEFAULT_PORTS.to_vec(),
            extra_units: Vec::new(),
            api_health_url: DEFAULT_API_HEALTH_URL.to_string(),
            pg_socket_dir: DEFAULT_PG_SOCKET_DIR.to_string(),
            pg_data_dir: DEFAULT_PG_DATA_DIR.to_string(),
        }
    }
}

impl ServerGate {
    /// Construct with custom ports.
    pub fn with_ports(ports: Vec<u16>) -> Self {
        Self {
            ports,
            extra_units: Vec::new(),
            api_health_url: DEFAULT_API_HEALTH_URL.to_string(),
            pg_socket_dir: DEFAULT_PG_SOCKET_DIR.to_string(),
            pg_data_dir: DEFAULT_PG_DATA_DIR.to_string(),
        }
    }
}

#[async_trait]
impl HealthGate for ServerGate {
    fn name(&self) -> &'static str {
        "server"
    }

    fn error_code(&self) -> UpdateErrorCode {
        UpdateErrorCode::HealthGateFailed
    }

    async fn check(&self) -> Result<HealthGateResult, HealthGateError> {
        let mut details = Vec::new();

        // 1. Check sshd is active.
        let sshd = tokio::process::Command::new("systemctl")
            .args(["is-active", "--quiet", "sshd.service"])
            .status()
            .await;
        let sshd_ok = matches!(sshd, Ok(s) if s.success());
        if sshd_ok {
            details.push("sshd active".to_string());
        } else {
            // Try ssh.service as an alternative name.
            let ssh = tokio::process::Command::new("systemctl")
                .args(["is-active", "--quiet", "ssh.service"])
                .status()
                .await;
            if matches!(ssh, Ok(s) if s.success()) {
                details.push("ssh active".to_string());
            } else {
                return Err(HealthGateError::new(
                    UpdateErrorCode::HealthGateFailed,
                    "neither sshd.service nor ssh.service is active",
                ));
            }
        }

        // 2. Check nginx (or apache2) is active.
        let nginx = tokio::process::Command::new("systemctl")
            .args(["is-active", "--quiet", "nginx.service"])
            .status()
            .await;
        if matches!(nginx, Ok(s) if s.success()) {
            details.push("nginx active".to_string());
        } else {
            let apache = tokio::process::Command::new("systemctl")
                .args(["is-active", "--quiet", "apache2.service"])
                .status()
                .await;
            if matches!(apache, Ok(s) if s.success()) {
                details.push("apache2 active".to_string());
            } else {
                // No reverse proxy — not a hard failure on server edition
                // (the device may be a compute-only server without a web tier).
                details.push("no reverse proxy (compute-only?)".to_string());
            }
        }

        // 3. Check extra units.
        for unit in &self.extra_units {
            let active = tokio::process::Command::new("systemctl")
                .args(["is-active", "--quiet", unit])
                .status()
                .await;
            if !matches!(active, Ok(s) if s.success()) {
                return Err(HealthGateError::new(
                    UpdateErrorCode::HealthGateFailed,
                    format!("required unit {} not active", unit),
                ));
            }
        }

        // 4. Check ports are listening (TCP connect to localhost).
        let mut failed_ports = Vec::new();
        for port in &self.ports {
            let addr = format!("127.0.0.1:{port}");
            match tokio::time::timeout(
                Duration::from_secs(2),
                TcpStream::connect(&addr),
            )
            .await
            {
                Ok(Ok(_)) => {}
                _ => failed_ports.push(*port),
            }
        }

        if !failed_ports.is_empty() {
            return Err(HealthGateError::new(
                UpdateErrorCode::HealthGateFailed,
                format!("ports not listening: {}", failed_ports.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(", ")),
            ));
        }
        details.push(format!("{} ports listening", self.ports.len()));

        // 5. (SubTask 3.7) PostgreSQL ready — embedded PG socket + data dir.
        let socket_file = format!("{}/.s.PGSQL.5432", self.pg_socket_dir);
        let socket_dir_ok = tokio::fs::metadata(&self.pg_socket_dir).await.is_ok();
        let socket_file_ok = tokio::fs::metadata(&socket_file).await.is_ok();
        let data_dir_ok = tokio::fs::metadata(&self.pg_data_dir).await.is_ok();

        if !socket_dir_ok || !data_dir_ok {
            return Err(HealthGateError::new(
                UpdateErrorCode::HealthGateFailed,
                format!(
                    "PostgreSQL paths missing: socket_dir={} data_dir={}",
                    self.pg_socket_dir, self.pg_data_dir
                ),
            ));
        }
        if !socket_file_ok {
            return Err(HealthGateError::new(
                UpdateErrorCode::HealthGateFailed,
                format!("PostgreSQL socket not ready: {} absent", socket_file),
            ));
        }
        // Deeper probe via pg_isready if available (best-effort).
        let pg_isready = tokio::process::Command::new("pg_isready")
            .args(["-h", &self.pg_socket_dir])
            .output()
            .await;
        match pg_isready {
            Ok(o) if o.status.success() => {
                details.push("PostgreSQL ready (pg_isready ok)".into());
            }
            Ok(o) => {
                let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                // pg_isready present but PG not ready — hard failure.
                return Err(HealthGateError::new(
                    UpdateErrorCode::HealthGateFailed,
                    format!("PostgreSQL not ready: {s}"),
                ));
            }
            Err(_) => {
                // pg_isready not installed — socket-file check above is enough.
                details.push("PostgreSQL socket present (pg_isready unavailable)".into());
            }
        }

        // 6. (SubTask 3.7) AgentX/API /health endpoint.
        let curl = tokio::process::Command::new("curl")
            .args(["-fsS", "--max-time", "3", "-o", "/dev/null", "-w", "%{http_code}"])
            .arg(&self.api_health_url)
            .output()
            .await;
        match curl {
            Ok(o) if o.status.success() => {
                let code = String::from_utf8_lossy(&o.stdout).trim().to_string();
                details.push(format!("AgentX API /health HTTP {code}"));
            }
            Ok(o) => {
                let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
                return Err(HealthGateError::new(
                    UpdateErrorCode::HealthGateFailed,
                    format!(
                        "AgentX API /health failed (curl exit {}): {}",
                        o.status.code().unwrap_or(-1),
                        stderr
                    ),
                ));
            }
            Err(_) => {
                // curl unavailable — fall back to TCP probe on the API port.
                let reachable = tcp_probe("127.0.0.1", 18086).await.unwrap_or(false);
                if reachable {
                    details.push("AgentX API TCP port reachable (curl unavailable)".into());
                } else {
                    return Err(HealthGateError::new(
                        UpdateErrorCode::HealthGateFailed,
                        "AgentX API not reachable (curl + TCP probe both failed)",
                    ));
                }
            }
        }

        // 7. (SubTask 3.7) Audit chain non-empty cross-check.
        match tokio::fs::read_to_string(AUDIT_CHAIN_PATH).await {
            Ok(content) => {
                // Count non-empty lines (JSONL entries).
                let entries = content.lines().filter(|l| !l.trim().is_empty()).count();
                if entries == 0 {
                    return Err(HealthGateError::new(
                        UpdateErrorCode::HealthGateFailed,
                        format!("audit chain empty at {AUDIT_CHAIN_PATH}"),
                    ));
                }
                details.push(format!("audit chain: {entries} entries"));
            }
            Err(_) => {
                // security gate already flags absence — here we just note it.
                details.push("audit chain: not found (see security gate)".into());
            }
        }

        // 8. (SubTask 3.7) Remote management callback timer (best-effort).
        let timer_active = tokio::process::Command::new("systemctl")
            .args(["is-active", "--quiet", REMOTE_MGMT_TIMER])
            .status()
            .await;
        match timer_active {
            Ok(s) if s.success() => {
                details.push(format!("remote-mgmt timer {REMOTE_MGMT_TIMER} active"));
            }
            _ => {
                // Soft warning — the device may not be enrolled in remote mgmt.
                details.push(format!(
                    "remote-mgmt timer {REMOTE_MGMT_TIMER} not active (warning)"
                ));
            }
        }

        Ok(HealthGateResult {
            gate_name: "server".into(),
            passed: true,
            detail: Some(details.join("; ")),
        })
    }
}

/// Best-effort TCP connect probe with a 2s timeout.
async fn tcp_probe(host: &str, port: u16) -> Result<bool, ()> {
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
    fn server_gate_name() {
        assert_eq!(ServerGate::default().name(), "server");
    }

    #[test]
    fn server_gate_error_code() {
        assert_eq!(ServerGate::default().error_code(), UpdateErrorCode::HealthGateFailed);
    }

    #[test]
    fn server_gate_default_ports() {
        let gate = ServerGate::default();
        assert!(gate.ports.contains(&22));
        assert!(gate.ports.contains(&80));
        assert!(gate.ports.contains(&443));
    }

    #[test]
    fn server_gate_custom_ports() {
        let gate = ServerGate::with_ports(vec![8080, 8443]);
        assert_eq!(gate.ports, vec![8080, 8443]);
    }

    #[test]
    fn server_gate_default_pg_paths_exposed() {
        // Sanity: the PG paths match the embedded-PG conventions in
        // `crates/product-agentx/src/pg_embedded.rs` (home/run/pg + home/data/pgvector-db).
        let gate = ServerGate::default();
        assert_eq!(gate.pg_socket_dir, "/home/agentx/run/pg");
        assert_eq!(gate.pg_data_dir, "/home/agentx/data/pgvector-db");
        assert_eq!(gate.api_health_url, DEFAULT_API_HEALTH_URL);
    }
}
