use crate::config::{ConfigStore, EntitlementConfig, EntitlementValidationReport, RuntimeMode};
use crate::evidence::{AuditTrailEntry, DeliveryEvidence, EvidenceStore, EvidenceType};
use crate::identity::IdentityBootstrap;
use crate::install::{InstallPipeline, SelfCheckReport};
use crate::lifecycle::LifecycleSupervisor;
use crate::runtime::{RuntimeShell, RuntimeStatusEvidence};
use crate::upgrade::{RollbackResult, UpgradeExecutor, UpgradePlan};
use crate::watchdog::{ProcessWatchdog, WatchdogReport};
use chrono::Utc;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LocalDeliveryLoopReport {
    pub agin: String,
    pub instance_id: String,
    pub version: String,
    pub self_check: SelfCheckReport,
    pub runtime_status: RuntimeStatusEvidence,
    pub upgrade_plan: UpgradePlan,
    pub rollback_result: RollbackResult,
    pub watchdog: WatchdogReport,
    pub entitlement: EntitlementValidationReport,
    pub evidence_count: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum LocalDeliveryLoopError {
    #[error("entitlement validation failed: {0:?}")]
    Entitlement(Vec<crate::config::EntitlementFailureKind>),
    #[error("identity error: {0}")]
    Identity(#[from] crate::identity::IdentityError),
    #[error("config error: {0}")]
    Config(#[from] crate::config::ConfigError),
    #[error("lifecycle error: {0}")]
    Lifecycle(#[from] crate::lifecycle::LifecycleError),
    #[error("evidence error: {0}")]
    Evidence(#[from] crate::evidence::EvidenceError),
    #[error("upgrade error: {0}")]
    Upgrade(#[from] crate::upgrade::UpgradeError),
    #[error("runtime error: {0}")]
    Runtime(#[from] crate::runtime::RuntimeError),
    #[error("watchdog error: {0}")]
    Watchdog(#[from] crate::watchdog::WatchdogError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}

pub struct LocalDeliveryLoop {
    home: PathBuf,
}

impl LocalDeliveryLoop {
    pub fn new(home: PathBuf) -> Self {
        Self { home }
    }

    pub fn run_install_self_check_status_upgrade_rollback(
        &self,
        agent_name: &str,
        version: &str,
        to_version: &str,
        entitlement: EntitlementConfig,
    ) -> Result<LocalDeliveryLoopReport, LocalDeliveryLoopError> {
        let entitlement_report = ConfigStore::validate_entitlement_config(&entitlement);
        if !entitlement_report.valid {
            return Err(LocalDeliveryLoopError::Entitlement(
                entitlement_report.failures.clone(),
            ));
        }

        let mut lifecycle = LifecycleSupervisor::new(self.home.clone());
        let identity = lifecycle.install(agent_name, version)?;
        lifecycle.configure()?;
        lifecycle.activate()?;
        lifecycle.start()?;
        lifecycle.save_state()?;

        let config_store = ConfigStore::new(self.home.join("config"));
        let mut config = config_store.load_config()?;
        config.runtime_mode = RuntimeMode::Standalone;
        config.entitlement = Some(entitlement);
        config_store.save_config(&config)?;

        let identity_bootstrap = IdentityBootstrap::new(self.home.join("identity"));
        let mut active_identity = identity_bootstrap.load()?;
        active_identity.activate();
        identity_bootstrap.save(&active_identity)?;

        let evidence_store = EvidenceStore::new(self.home.clone());
        evidence_store.save_evidence(&DeliveryEvidence::new(
            EvidenceType::InstallCompleted,
            &identity.agin,
            version,
            "Local delivery loop installation completed",
            serde_json::json!({
                "instance_id": identity.instance_id,
                "entitlement_id": config.entitlement.as_ref().map(|item| item.entitlement_id.clone()),
            }),
        ))?;
        evidence_store.save_audit_entry(&AuditTrailEntry::new(
            &identity.agin,
            "local_delivery_install",
            "product-agentx",
            Some("install stage completed with structured entitlement".to_string()),
        ))?;

        let self_check = InstallPipeline::new(self.home.clone())
            .run_self_check_with_evidence(&identity.agin, version)?;

        let mut runtime_probe = self.start_acceptance_runtime_probe()?;
        let shell = RuntimeShell::new(self.home.clone());
        let runtime_status = shell.persist_runtime_status_evidence(
            &identity.agin,
            &identity.instance_id,
            version,
        )?;

        let package_path = self.create_acceptance_upgrade_package(to_version)?;
        let mut upgrade =
            UpgradeExecutor::new(self.home.clone()).with_local_package_path(package_path.clone());
        let _upgrade_plan = upgrade.create_plan(version, to_version, None, &[])?;
        let upgrade_plan = match upgrade.execute() {
            Ok(plan) => plan,
            Err(error) => {
                Self::finish_acceptance_runtime_probe(&mut runtime_probe);
                return Err(error.into());
            }
        };
        evidence_store.save_evidence(&DeliveryEvidence::new(
            if upgrade_plan.status == crate::upgrade::UpgradeStatus::Completed {
                EvidenceType::UpgradeCompleted
            } else {
                EvidenceType::UpgradeFailed
            },
            &identity.agin,
            to_version,
            "Local delivery loop local upgrade executed",
            serde_json::json!({
                "plan_id": upgrade_plan.plan_id,
                "from_version": upgrade_plan.from_version,
                "to_version": upgrade_plan.to_version,
                "status": upgrade_plan.status,
                "package_path": package_path,
                "steps_total": upgrade_plan.steps.len(),
                "steps_completed": upgrade_plan.steps.iter().filter(|step| step.completed).count(),
            }),
        ))?;
        evidence_store.save_audit_entry(&AuditTrailEntry::new(
            &identity.agin,
            "local_delivery_upgrade",
            "product-agentx",
            Some(format!(
                "{} -> {} local upgrade executed",
                version, to_version
            )),
        ))?;

        let rollback_result = match upgrade.rollback() {
            Ok(result) => result,
            Err(error) => {
                Self::finish_acceptance_runtime_probe(&mut runtime_probe);
                return Err(error.into());
            }
        };
        Self::finish_acceptance_runtime_probe(&mut runtime_probe);
        evidence_store.save_evidence(&DeliveryEvidence::new(
            if rollback_result.success {
                EvidenceType::RollbackCompleted
            } else {
                EvidenceType::RollbackFailed
            },
            &identity.agin,
            &rollback_result.to_version,
            "Local delivery loop rollback executed",
            serde_json::json!({
                "checkpoint_id": rollback_result.checkpoint_id,
                "from_version": rollback_result.from_version,
                "to_version": rollback_result.to_version,
                "success": rollback_result.success,
                "validated_at": Utc::now(),
            }),
        ))?;
        evidence_store.save_audit_entry(&AuditTrailEntry::new(
            &identity.agin,
            "local_delivery_rollback",
            "product-agentx",
            Some(format!(
                "{} -> {} rollback executed",
                rollback_result.from_version, rollback_result.to_version
            )),
        ))?;

        let mut watchdog = ProcessWatchdog::new(self.home.join("watchdog"));
        let _ = watchdog.load_state();
        if !watchdog.is_running() {
            watchdog.start_watch()?;
        }
        let watchdog_report = watchdog.generate_report();
        evidence_store.save_evidence(&DeliveryEvidence::new(
            EvidenceType::HealthReport,
            &identity.agin,
            &rollback_result.to_version,
            "Local delivery loop watchdog health observed",
            serde_json::to_value(&watchdog_report)?,
        ))?;
        evidence_store.save_audit_entry(&AuditTrailEntry::new(
            &identity.agin,
            "local_delivery_watchdog_health",
            "product-agentx",
            Some(format!("watchdog healthy: {}", watchdog_report.is_healthy)),
        ))?;

        let evidence_count = evidence_store.list_evidence()?.len();

        Ok(LocalDeliveryLoopReport {
            agin: identity.agin,
            instance_id: identity.instance_id,
            version: version.to_string(),
            self_check,
            runtime_status,
            upgrade_plan,
            rollback_result,
            watchdog: watchdog_report,
            entitlement: entitlement_report,
            evidence_count,
        })
    }

    fn start_acceptance_runtime_probe(&self) -> io::Result<Option<Child>> {
        #[cfg(unix)]
        {
            let child = std::process::Command::new("sleep")
                .arg("300")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            let pid = child.id();
            fs::write(self.home.join("agentx.pid"), pid.to_string())?;
            let runtime_dir = self.home.join("runtime");
            fs::create_dir_all(&runtime_dir)?;
            fs::write(runtime_dir.join("agentx.pid"), pid.to_string())?;
            Ok(Some(child))
        }
        #[cfg(not(unix))]
        {
            fs::write(self.home.join("agentx.pid"), std::process::id().to_string())?;
            Ok(None)
        }
    }

    fn finish_acceptance_runtime_probe(runtime_probe: &mut Option<Child>) {
        let Some(child) = runtime_probe.as_mut() else {
            return;
        };
        match child.try_wait() {
            Ok(Some(_)) => {}
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            Err(_) => {}
        }
    }

    fn create_acceptance_upgrade_package(&self, to_version: &str) -> io::Result<PathBuf> {
        let binary_name = if cfg!(windows) {
            "agentx.exe"
        } else {
            "agentx"
        };

        let current_bin_dir = self.home.join("bin");
        fs::create_dir_all(&current_bin_dir)?;
        let current_bin = current_bin_dir.join(binary_name);
        if !current_bin.exists() {
            fs::write(&current_bin, b"agentx current acceptance binary\n")?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&current_bin, fs::Permissions::from_mode(0o755));
            }
        }

        let package_root = self.home.join("acceptance_package");
        if package_root.exists() {
            let _ = fs::remove_dir_all(&package_root);
        }
        fs::create_dir_all(package_root.join("bin"))?;
        fs::create_dir_all(package_root.join("config"))?;
        let package_bin = package_root.join("bin").join(binary_name);
        fs::write(
            &package_bin,
            format!("agentx acceptance binary {to_version}\n"),
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&package_bin, fs::Permissions::from_mode(0o755));
        }
        fs::write(
            package_root.join("config").join("agent.config.json"),
            serde_json::json!({
                "agent_name": "agentx-local-acceptance",
                "version": to_version,
                "runtime": "agentx",
                "package_sha256": hex::encode(Sha256::digest(format!("agentx acceptance binary {to_version}\n"))),
            })
            .to_string(),
        )?;

        let archive_path = self.home.join(format!("agentx-{to_version}.tar.gz"));
        let archive = fs::File::create(&archive_path)?;
        let encoder = flate2::write::GzEncoder::new(archive, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        builder.append_path_with_name(&package_bin, format!("bin/{binary_name}"))?;
        builder.append_path_with_name(
            package_root.join("config").join("agent.config.json"),
            "config/agent.config.json",
        )?;
        builder.finish()?;
        Ok(archive_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{EntitlementConfig, EntitlementSubject};
    use crate::evidence::EvidenceType;
    use crate::install::CheckStatus;
    use crate::runtime::{HealthStatus, ShellStatus};
    use crate::upgrade::UpgradeStatus;

    fn valid_entitlement() -> EntitlementConfig {
        EntitlementConfig {
            license_id: "lic-local".to_string(),
            entitlement_id: "ent-local".to_string(),
            deploy_token_ref: "vault:deploy-token".to_string(),
            subject: EntitlementSubject {
                organization_id: "org-local".to_string(),
                environment: "test".to_string(),
                product_line: "ENTERPRISE_OS".to_string(),
                fleet_id: Some("fleet-local".to_string()),
            },
            issued_at: Utc::now(),
            expires_at: Some(Utc::now() + chrono::Duration::days(7)),
            features: vec!["runtime".to_string(), "upgrade".to_string()],
            signature: Some("sig-local-test".to_string()),
        }
    }

    #[test]
    fn test_local_delivery_loop_install_self_check_runtime_upgrade_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let report = LocalDeliveryLoop::new(dir.path().to_path_buf())
            .run_install_self_check_status_upgrade_rollback(
                "loop-agent",
                "0.1.0",
                "0.2.0",
                valid_entitlement(),
            )
            .unwrap();

        assert!(report.agin.starts_with("agin-"));
        assert_eq!(report.self_check.overall_status, CheckStatus::Pass);
        assert_eq!(report.runtime_status.shell_status, ShellStatus::Idle);
        assert_eq!(report.runtime_status.health_status, HealthStatus::Healthy);
        assert_eq!(report.upgrade_plan.status, UpgradeStatus::Completed);
        assert!(report.rollback_result.success);
        assert!(report.watchdog.is_healthy);
        assert!(report.entitlement.valid);

        let evidence = EvidenceStore::new(dir.path().to_path_buf())
            .list_evidence()
            .unwrap();
        assert!(evidence
            .iter()
            .any(|item| item.evidence_type == EvidenceType::InstallCompleted));
        assert!(evidence
            .iter()
            .any(|item| item.evidence_type == EvidenceType::SelfCheckPassed));
        assert!(evidence
            .iter()
            .any(|item| item.evidence_type == EvidenceType::RuntimeStatus));
        assert!(evidence
            .iter()
            .any(|item| item.evidence_type == EvidenceType::UpgradeCompleted));
        assert!(evidence
            .iter()
            .any(|item| item.evidence_type == EvidenceType::RollbackCompleted));
        assert!(evidence
            .iter()
            .any(|item| item.evidence_type == EvidenceType::HealthReport));

        let upgrade_evidence = UpgradeExecutor::new(dir.path().to_path_buf())
            .list_acceptance_evidence()
            .unwrap();
        assert!(upgrade_evidence.iter().any(|item| {
            item.kind == crate::upgrade::UpgradeEvidenceKind::UpgradeCompleted && item.success
        }));
        assert!(upgrade_evidence.iter().any(|item| {
            item.kind == crate::upgrade::UpgradeEvidenceKind::RollbackCompleted && item.success
        }));
    }

    #[test]
    fn test_local_delivery_loop_rejects_unstructured_entitlement() {
        let dir = tempfile::tempdir().unwrap();
        let mut entitlement = valid_entitlement();
        entitlement.deploy_token_ref.clear();
        let err = LocalDeliveryLoop::new(dir.path().to_path_buf())
            .run_install_self_check_status_upgrade_rollback(
                "loop-agent",
                "0.1.0",
                "0.2.0",
                entitlement,
            )
            .unwrap_err();
        assert!(matches!(err, LocalDeliveryLoopError::Entitlement(_)));
    }
}
