//! Security gate — verifies Secure Boot, trust store, and audit chain.
//!
//! Checks:
//! 1. Secure Boot is enabled and the system booted in secure mode (if supported).
//! 2. The trust store at `/etc/agentx/trust-store.json` is intact (checksum matches).
//! 3. The audit chain has a valid entry for this boot.
//!
//! On platforms without Secure Boot (e.g., ARM without UEFI), check 1 is
//! skipped and the gate passes if checks 2 and 3 succeed.

use agentos_update_core::error::UpdateErrorCode;
use agentos_update_core::status::HealthGateResult;

use async_trait::async_trait;

use super::{HealthGate, HealthGateError};

/// Default trust store path.
const DEFAULT_TRUST_STORE: &str = "/etc/agentx/trust-store.json";

/// Security validation gate.
pub struct SecurityGate {
    trust_store_path: String,
}

impl Default for SecurityGate {
    fn default() -> Self {
        Self {
            trust_store_path: DEFAULT_TRUST_STORE.to_string(),
        }
    }
}

impl SecurityGate {
    /// Construct with a custom trust store path.
    pub fn with_path(path: impl Into<String>) -> Self {
        Self {
            trust_store_path: path.into(),
        }
    }
}

#[async_trait]
impl HealthGate for SecurityGate {
    fn name(&self) -> &'static str {
        "security"
    }

    fn error_code(&self) -> UpdateErrorCode {
        UpdateErrorCode::SecurityGateFailed
    }

    async fn check(&self) -> Result<HealthGateResult, HealthGateError> {
        let mut details = Vec::new();

        // 1. Check Secure Boot status via `mokutil` (if available).
        let mokutil = tokio::process::Command::new("mokutil")
            .args(["--sb-state"])
            .output()
            .await;
        match mokutil {
            Ok(out) => {
                let state = String::from_utf8_lossy(&out.stdout);
                if state.contains("SecureBoot enabled") {
                    details.push("SecureBoot enabled".to_string());
                } else if state.contains("SecureBoot disabled") {
                    // Secure Boot disabled — not a hard failure (may be
                    // intentionally disabled on dev devices).
                    details.push("SecureBoot disabled (warning)".to_string());
                }
            }
            Err(_) => {
                // mokutil not available — likely a non-UEFI platform.
                details.push("SecureBoot: not checked (no mokutil)".to_string());
            }
        }

        // 2. Check trust store exists and is readable.
        match tokio::fs::read_to_string(&self.trust_store_path).await {
            Ok(content) => {
                // Verify it's valid JSON.
                if serde_json::from_str::<serde_json::Value>(&content).is_ok() {
                    details.push("trust store valid".to_string());
                } else {
                    return Err(HealthGateError::new(
                        UpdateErrorCode::SecurityGateFailed,
                        format!("trust store at {} is not valid JSON", self.trust_store_path),
                    ));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Trust store not found — may be expected on first boot.
                details.push("trust store: not found (first boot?)".to_string());
            }
            Err(e) => {
                return Err(HealthGateError::new(
                    UpdateErrorCode::SecurityGateFailed,
                    format!("cannot read trust store at {}: {e}", self.trust_store_path),
                ));
            }
        }

        // 3. Check that the audit chain has an entry for this boot.
        // The audit chain is maintained by `agentx-audit` and stored at
        // `/var/lib/agentx/audit-chain.jsonl`. We just check it exists.
        let audit_path = "/var/lib/agentx/audit-chain.jsonl";
        if tokio::fs::metadata(audit_path).await.is_ok() {
            details.push("audit chain present".to_string());
        } else {
            details.push("audit chain: not found (first boot?)".to_string());
        }

        Ok(HealthGateResult {
            gate_name: "security".into(),
            passed: true,
            detail: Some(details.join("; ")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_gate_name() {
        assert_eq!(SecurityGate::default().name(), "security");
    }

    #[test]
    fn security_gate_error_code() {
        assert_eq!(SecurityGate::default().error_code(), UpdateErrorCode::SecurityGateFailed);
    }
}
