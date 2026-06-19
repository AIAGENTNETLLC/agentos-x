use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentXDeployPhase {
    Preflight,
    Download,
    Verify,
    Install,
    Configure,
    Register,
    HealthCheck,
    EvidenceWrite,
    Rollback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentXDeployStatus {
    Accepted,
    Blocked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentXDeployPreflight {
    pub status: AgentXDeployStatus,
    pub phases: Vec<AgentXDeployPhase>,
    pub error_code: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentXArtifactVerification {
    pub status: AgentXDeployStatus,
    pub checksum_sha256: String,
    pub error_code: Option<String>,
}

pub fn linux_systemd_preflight(
    os_family: &str,
    arch: &str,
    credential_ref: Option<&str>,
) -> AgentXDeployPreflight {
    let phases = vec![
        AgentXDeployPhase::Preflight,
        AgentXDeployPhase::Download,
        AgentXDeployPhase::Verify,
        AgentXDeployPhase::Install,
        AgentXDeployPhase::Configure,
        AgentXDeployPhase::Register,
        AgentXDeployPhase::HealthCheck,
        AgentXDeployPhase::EvidenceWrite,
    ];
    if !matches!(os_family.trim(), "linux" | "ubuntu" | "debian") {
        return AgentXDeployPreflight {
            status: AgentXDeployStatus::Blocked,
            phases,
            error_code: Some("unsupported_os_family".to_string()),
            message: "AgentX one-click deploy v1 requires a Linux/systemd target".to_string(),
        };
    }
    if !matches!(arch.trim(), "x86_64" | "aarch64") {
        return AgentXDeployPreflight {
            status: AgentXDeployStatus::Blocked,
            phases,
            error_code: Some("unsupported_arch".to_string()),
            message: "AgentX one-click deploy v1 supports x86_64 and aarch64".to_string(),
        };
    }
    // B-3(lead review):no-master-key 凭据=DEPLOY_REGISTER_TOKEN(明文),非空即可,不再 require vault: 前缀。
    if credential_ref.unwrap_or_default().trim().is_empty() {
        return AgentXDeployPreflight {
            status: AgentXDeployStatus::Blocked,
            phases,
            error_code: Some("credential_missing".to_string()),
            message: "AgentX deployment requires a deploy credential (DEPLOY_REGISTER_TOKEN)".to_string(),
        };
    }
    AgentXDeployPreflight {
        status: AgentXDeployStatus::Accepted,
        phases,
        error_code: None,
        message: "AgentX deployment target preflight accepted".to_string(),
    }
}

pub fn verify_artifact_checksum(
    artifact_path: &Path,
    expected_sha256: &str,
) -> Result<AgentXArtifactVerification, std::io::Error> {
    let body = std::fs::read(artifact_path)?;
    let actual = hex::encode(Sha256::digest(&body));
    let accepted = actual.eq_ignore_ascii_case(expected_sha256.trim());
    Ok(AgentXArtifactVerification {
        status: if accepted {
            AgentXDeployStatus::Accepted
        } else {
            AgentXDeployStatus::Blocked
        },
        checksum_sha256: actual,
        error_code: (!accepted).then(|| "checksum_failed".to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deploy_preflight_requires_linux_arch_and_vault_credential() {
        let accepted = linux_systemd_preflight("linux", "x86_64", Some("vault:ssh-prod"));
        assert_eq!(accepted.status, AgentXDeployStatus::Accepted);
        assert!(accepted.phases.contains(&AgentXDeployPhase::Register));

        let missing_credential = linux_systemd_preflight("linux", "x86_64", None);
        assert_eq!(missing_credential.status, AgentXDeployStatus::Blocked);
        assert_eq!(
            missing_credential.error_code.as_deref(),
            Some("credential_missing")
        );

        let unsupported = linux_systemd_preflight("windows", "x86_64", Some("vault:ssh-prod"));
        assert_eq!(
            unsupported.error_code.as_deref(),
            Some("unsupported_os_family")
        );
    }

    #[test]
    fn checksum_mismatch_blocks_artifact_install() {
        let dir = tempfile::tempdir().unwrap();
        let artifact = dir.path().join("agentx.tar.gz");
        std::fs::write(&artifact, b"agentx").unwrap();
        let expected = hex::encode(Sha256::digest(b"agentx"));
        let ok = verify_artifact_checksum(&artifact, &expected).unwrap();
        assert_eq!(ok.status, AgentXDeployStatus::Accepted);

        let mismatch = verify_artifact_checksum(&artifact, "00").unwrap();
        assert_eq!(mismatch.status, AgentXDeployStatus::Blocked);
        assert_eq!(mismatch.error_code.as_deref(), Some("checksum_failed"));
    }
}
