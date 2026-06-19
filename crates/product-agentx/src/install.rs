use crate::evidence::{DeliveryEvidence, EvidenceError, EvidenceStore, EvidenceType};
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckRequirement {
    RequiredForSale,
    RequiredForRuntime,
    Advisory,
}

impl Default for CheckRequirement {
    fn default() -> Self {
        Self::RequiredForRuntime
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CheckResult {
    pub check_name: String,
    pub status: CheckStatus,
    pub message: String,
    pub detail: Option<String>,
    #[serde(default)]
    pub requirement: CheckRequirement,
    pub remediation: Option<String>,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ReadinessBlocker {
    pub check_name: String,
    pub requirement: CheckRequirement,
    pub message: String,
    pub remediation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SelfCheckReport {
    pub agent_agin: String,
    pub overall_status: CheckStatus,
    pub checks: Vec<CheckResult>,
    pub checked_at: DateTime<Utc>,
    pub environment: EnvironmentInfo,
    pub pre_sale_ready: bool,
    pub blockers: Vec<ReadinessBlocker>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EnvironmentInfo {
    pub os_type: String,
    pub os_version: String,
    pub arch: String,
    pub hostname: String,
    pub node_version: Option<String>,
    pub runtime_version: String,
    pub disk_available_bytes: Option<u64>,
    pub memory_available_bytes: Option<u64>,
}

impl EnvironmentInfo {
    pub fn gather() -> Self {
        Self {
            os_type: std::env::consts::OS.to_string(),
            os_version: String::new(),
            arch: std::env::consts::ARCH.to_string(),
            hostname: std::env::var("HOSTNAME")
                .or_else(|_| std::env::var("COMPUTERNAME"))
                .unwrap_or_else(|_| "unknown".to_string()),
            node_version: None,
            runtime_version: env!("CARGO_PKG_VERSION").to_string(),
            disk_available_bytes: None,
            memory_available_bytes: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum InstallStep {
    EnvironmentCheck,
    IdentityBootstrap,
    ConfigInit,
    DependencyVerify,
    StorageInit,
    SelfCheck,
    FirstStart,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct InstallStepResult {
    pub step: InstallStep,
    pub success: bool,
    pub message: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct InstallReport {
    pub agent_agin: String,
    pub version: String,
    pub steps: Vec<InstallStepResult>,
    pub overall_success: bool,
    pub started_at: DateTime<Utc>,
    pub completed_at: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("environment check failed: {0}")]
    EnvironmentCheck(String),
    #[error("identity bootstrap failed: {0}")]
    IdentityBootstrap(String),
    #[error("config init failed: {0}")]
    ConfigInit(String),
    #[error("dependency missing: {0}")]
    DependencyMissing(String),
    #[error("storage init failed: {0}")]
    StorageInit(String),
    #[error("self check failed: {0}")]
    SelfCheck(String),
    #[error("first start failed: {0}")]
    FirstStart(String),
    #[error("install already completed: {0}")]
    AlreadyInstalled(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

pub struct InstallPipeline {
    install_dir: PathBuf,
}

impl InstallPipeline {
    pub fn new(install_dir: PathBuf) -> Self {
        Self { install_dir }
    }

    pub fn check_environment(&self) -> Vec<CheckResult> {
        let mut results = Vec::new();
        let env_info = EnvironmentInfo::gather();

        results.push(CheckResult {
            check_name: "os_compatibility".to_string(),
            status: CheckStatus::Pass,
            message: format!("OS: {} / Arch: {}", env_info.os_type, env_info.arch),
            detail: None,
            requirement: CheckRequirement::RequiredForSale,
            remediation: Some(
                "Use a supported release target from the AGENT X artifact matrix".to_string(),
            ),
            checked_at: Utc::now(),
        });

        let storage_path = self.install_dir.join("storage");
        let storage_ok = std::fs::create_dir_all(&storage_path).is_ok();
        results.push(CheckResult {
            check_name: "storage_writable".to_string(),
            status: if storage_ok {
                CheckStatus::Pass
            } else {
                CheckStatus::Fail
            },
            message: if storage_ok {
                "Storage directory writable".to_string()
            } else {
                "Storage directory not writable".to_string()
            },
            detail: Some(storage_path.to_string_lossy().to_string()),
            requirement: CheckRequirement::RequiredForSale,
            remediation: Some(
                "Choose an AGENTX_HOME path writable by the target runtime user".to_string(),
            ),
            checked_at: Utc::now(),
        });

        let config_path = self.install_dir.join("config");
        let config_ok = std::fs::create_dir_all(&config_path).is_ok();
        results.push(CheckResult {
            check_name: "config_writable".to_string(),
            status: if config_ok {
                CheckStatus::Pass
            } else {
                CheckStatus::Fail
            },
            message: if config_ok {
                "Config directory writable".to_string()
            } else {
                "Config directory not writable".to_string()
            },
            detail: Some(config_path.to_string_lossy().to_string()),
            requirement: CheckRequirement::RequiredForSale,
            remediation: Some("Create the config directory with runtime-user write permissions before customer handoff".to_string()),
            checked_at: Utc::now(),
        });

        results
    }

    pub fn readiness_blockers(checks: &[CheckResult]) -> Vec<ReadinessBlocker> {
        checks
            .iter()
            .filter(|check| {
                check.status == CheckStatus::Fail
                    && matches!(check.requirement, CheckRequirement::RequiredForSale)
            })
            .map(|check| ReadinessBlocker {
                check_name: check.check_name.clone(),
                requirement: check.requirement,
                message: check.message.clone(),
                remediation: check.remediation.clone(),
            })
            .collect()
    }

    pub fn run_self_check(&self, agin: &str) -> SelfCheckReport {
        let env_results = self.check_environment();
        let mut checks = env_results;

        checks.push(CheckResult {
            check_name: "identity_present".to_string(),
            status: if !agin.is_empty() {
                CheckStatus::Pass
            } else {
                CheckStatus::Fail
            },
            message: if !agin.is_empty() {
                format!("AGIN present: {}", agin)
            } else {
                "AGIN missing".to_string()
            },
            detail: None,
            requirement: CheckRequirement::RequiredForSale,
            remediation: Some(
                "Run 'agentx install --name <name>' or restore identity.json before delivery"
                    .to_string(),
            ),
            checked_at: Utc::now(),
        });

        let identity_path = self.install_dir.join("identity").join("identity.json");
        checks.push(CheckResult {
            check_name: "identity_file".to_string(),
            status: if identity_path.exists() {
                CheckStatus::Pass
            } else {
                CheckStatus::Fail
            },
            message: if identity_path.exists() {
                "Identity file exists".to_string()
            } else {
                "Identity file missing".to_string()
            },
            detail: Some(identity_path.to_string_lossy().to_string()),
            requirement: CheckRequirement::RequiredForSale,
            remediation: Some("Run setup or restore the provisioned identity file; do not ship an anonymous runtime".to_string()),
            checked_at: Utc::now(),
        });

        let config_path = self.install_dir.join("config").join("agent.config.json");
        checks.push(CheckResult {
            check_name: "config_file".to_string(),
            status: if config_path.exists() {
                CheckStatus::Pass
            } else {
                CheckStatus::Fail
            },
            message: if config_path.exists() {
                "Config file exists".to_string()
            } else {
                "Config file missing".to_string()
            },
            detail: Some(config_path.to_string_lossy().to_string()),
            requirement: CheckRequirement::RequiredForSale,
            remediation: Some(
                "Run 'agentx setup' or provision agent.config.json before acceptance".to_string(),
            ),
            checked_at: Utc::now(),
        });

        let blockers = Self::readiness_blockers(&checks);
        let pre_sale_ready = blockers.is_empty();
        let overall = if checks.iter().any(|c| c.status == CheckStatus::Fail) {
            CheckStatus::Fail
        } else if checks.iter().any(|c| c.status == CheckStatus::Warn) {
            CheckStatus::Warn
        } else {
            CheckStatus::Pass
        };

        SelfCheckReport {
            agent_agin: agin.to_string(),
            overall_status: overall,
            checks,
            checked_at: Utc::now(),
            environment: EnvironmentInfo::gather(),
            pre_sale_ready,
            blockers,
        }
    }

    pub fn run_self_check_with_evidence(
        &self,
        agin: &str,
        version: &str,
    ) -> Result<SelfCheckReport, EvidenceError> {
        let report = self.run_self_check(agin);
        let store = EvidenceStore::new(self.install_dir.clone());
        let evidence_type = if report.overall_status == CheckStatus::Pass {
            EvidenceType::SelfCheckPassed
        } else {
            EvidenceType::SelfCheckFailed
        };
        store.save_evidence(&DeliveryEvidence::new(
            evidence_type,
            agin,
            version,
            "AGENT X self-check completed",
            serde_json::json!({
                "overall_status": format!("{:?}", report.overall_status),
                "pre_sale_ready": report.pre_sale_ready,
                "checks_total": report.checks.len(),
                "blockers": report.blockers,
            }),
        ))?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_environment_check() {
        let dir = tempfile::tempdir().unwrap();
        let pipeline = InstallPipeline::new(dir.path().to_path_buf());
        let results = pipeline.check_environment();
        assert!(!results.is_empty());
        assert!(results.iter().all(|r| r.status == CheckStatus::Pass));
    }

    #[test]
    fn test_self_check() {
        let dir = tempfile::tempdir().unwrap();
        let pipeline = InstallPipeline::new(dir.path().to_path_buf());
        let report = pipeline.run_self_check("agin-test");
        assert_eq!(report.agent_agin, "agin-test");
        assert!(report.checks.len() >= 3);
    }

    #[test]
    fn test_self_check_missing_identity() {
        let dir = tempfile::tempdir().unwrap();
        let pipeline = InstallPipeline::new(dir.path().to_path_buf());
        let report = pipeline.run_self_check("");
        assert_eq!(report.overall_status, CheckStatus::Fail);
        assert!(!report.pre_sale_ready);
        assert!(report
            .blockers
            .iter()
            .any(|b| b.check_name == "identity_present"));
    }

    #[test]
    fn test_required_for_sale_blockers_ignore_advisory_failures() {
        let checks = vec![
            CheckResult {
                check_name: "advisory".to_string(),
                status: CheckStatus::Fail,
                message: "advisory failed".to_string(),
                detail: None,
                requirement: CheckRequirement::Advisory,
                remediation: None,
                checked_at: Utc::now(),
            },
            CheckResult {
                check_name: "sale_gate".to_string(),
                status: CheckStatus::Fail,
                message: "sale gate failed".to_string(),
                detail: None,
                requirement: CheckRequirement::RequiredForSale,
                remediation: Some("fix before sale".to_string()),
                checked_at: Utc::now(),
            },
        ];
        let blockers = InstallPipeline::readiness_blockers(&checks);
        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].check_name, "sale_gate");
    }

    #[test]
    fn test_environment_info_gather() {
        let info = EnvironmentInfo::gather();
        assert!(!info.os_type.is_empty());
        assert!(!info.arch.is_empty());
    }

    #[test]
    fn test_self_check_writes_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let pipeline = InstallPipeline::new(dir.path().to_path_buf());
        let report = pipeline
            .run_self_check_with_evidence("agin-test", "0.1.0")
            .unwrap();
        assert_eq!(report.agent_agin, "agin-test");
        let evidence = EvidenceStore::new(dir.path().to_path_buf())
            .list_evidence()
            .unwrap();
        assert_eq!(evidence.len(), 1);
        assert_eq!(evidence[0].evidence_type, EvidenceType::SelfCheckFailed);
    }
}
