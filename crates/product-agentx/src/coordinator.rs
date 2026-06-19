use crate::agent_comm::{AgentCommManager, CommReport};
use crate::capability::CapabilityBootstrap;
use crate::command::{Command, CommandManager, CommandReport};
use crate::config::{AgentXConfig, ConfigStore, RuntimeMode};
use crate::conflict::{ConflictReport, InstanceConflictDetector, InstanceInfo};
use crate::delivery::DeliveryManager;
use crate::evidence::{
    AcceptanceGateStatus, AcceptanceReport, AuditTrailEntry, DeliveryEvidence, EvidenceStore,
    EvidenceType,
};
use crate::identity::{AgentProductIdentity, IdentityBootstrap};
use crate::install::{CheckStatus, InstallPipeline};
use crate::lifecycle::{LifecyclePhase, LifecycleSupervisor};
use crate::memory::{MemoryEntry, MemoryManager, MemoryPriority, MemoryReport, MemoryType};
use crate::packager::ReleasePackager;
use crate::platform::{PlatformClient, PlatformEndpoint, RetryStrategy};
use crate::registration::{AgentRole, RegistrationError, RegistrationFlow, RuntimeConnectMode};
use crate::rollout::{RolloutConfig, RolloutManager, RolloutReport};
use crate::runtime::{NetworkHealthChecker, NetworkHealthReport, RestartPolicy, RuntimeShell};
use crate::state_sync::{StateSyncManager, SyncDirection};
use crate::system::SystemIntegration;
use crate::upgrade::UpgradeExecutor;

use crate::watchdog::ProcessWatchdog;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CoordinatorPhase {
    Uninitialized,
    Installing,
    Configuring,
    Activating,
    Starting,
    Running,
    Stopping,
    Upgrading,
    Crashed,
    Decommissioned,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CoordinatorStatus {
    pub phase: CoordinatorPhase,
    pub agin: Option<String>,
    pub instance_id: Option<String>,
    pub version: Option<String>,
    pub runtime_mode: RuntimeMode,
    pub started_at: Option<DateTime<Utc>>,
    pub uptime_seconds: Option<u64>,
    pub restart_count: u32,
    pub platform_connected: bool,
    pub organization_id: Option<String>,
    pub fleet_id: Option<String>,
    pub last_heartbeat_at: Option<DateTime<Utc>>,
    pub capabilities_loaded: u32,
    pub evidence_count: u32,
    pub watchdog_active: bool,

    pub instance_conflicts: u32,
    pub network_status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProductContext {
    pub home: String,
    pub agin: String,
    pub instance_id: String,
    pub version: String,
    pub runtime_mode: RuntimeMode,
    pub platform_endpoint: Option<String>,
    pub organization_id: Option<String>,
    pub fleet_id: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum CoordinatorError {
    #[error("invalid phase for operation: current={current:?}, required={required:?}")]
    InvalidPhase {
        current: CoordinatorPhase,
        required: CoordinatorPhase,
    },
    #[error("identity error: {0}")]
    Identity(#[from] crate::identity::IdentityError),
    #[error("config error: {0}")]
    Config(#[from] crate::config::ConfigError),
    #[error("lifecycle error: {0}")]
    Lifecycle(#[from] crate::lifecycle::LifecycleError),
    #[error("registration error: {0}")]
    Registration(#[from] crate::registration::RegistrationError),
    #[error("runtime error: {0}")]
    Runtime(#[from] crate::runtime::RuntimeError),
    #[error("upgrade error: {0}")]
    Upgrade(#[from] crate::upgrade::UpgradeError),
    #[error("capability error: {0}")]
    Capability(#[from] crate::capability::CapabilityError),
    #[error("evidence error: {0}")]
    Evidence(#[from] crate::evidence::EvidenceError),
    #[error("platform error: {0}")]
    Platform(#[from] crate::platform::PlatformError),

    #[error("watchdog error: {0}")]
    Watchdog(#[from] crate::watchdog::WatchdogError),
    #[error("conflict error: {0}")]
    Conflict(#[from] crate::conflict::ConflictError),
    #[error("state sync error: {0}")]
    StateSync(#[from] crate::state_sync::SyncError),
    #[error("comm error: {0}")]
    Comm(#[from] crate::agent_comm::CommError),
    #[error("memory error: {0}")]
    Memory(#[from] crate::memory::MemoryError),
    #[error("command error: {0}")]
    Command(#[from] crate::command::CommandError),
    #[error("rollout error: {0}")]
    Rollout(#[from] crate::rollout::RolloutError),
    #[error("install error: {0}")]
    Install(String),
    #[error("not initialized")]
    NotInitialized,
    #[error("already running")]
    AlreadyRunning,
    #[error("not running")]
    NotRunning,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}

pub struct ProductCoordinator {
    home: PathBuf,
    phase: CoordinatorPhase,
    identity: Option<AgentProductIdentity>,
    config: Option<AgentXConfig>,
    skip_remote_handshake: bool,
    cached_identity_bootstrap: Option<IdentityBootstrap>,
    cached_config_store: Option<ConfigStore>,
    cached_lifecycle_supervisor: Option<LifecycleSupervisor>,
    cached_registration_flow: Option<RegistrationFlow>,
    cached_runtime_shell: Option<RuntimeShell>,
    cached_install_pipeline: Option<InstallPipeline>,
    cached_upgrade_executor: Option<UpgradeExecutor>,
    cached_evidence_store: Option<EvidenceStore>,
    cached_platform_client: Option<PlatformClient>,
    cached_system_integration: Option<SystemIntegration>,
    cached_delivery_manager: Option<DeliveryManager>,
    cached_packager: Option<ReleasePackager>,
    cached_watchdog: Option<ProcessWatchdog>,

    cached_conflict_detector: Option<InstanceConflictDetector>,
    cached_state_sync: Option<StateSyncManager>,
    cached_agent_comm: Option<AgentCommManager>,
    cached_memory: Option<MemoryManager>,
    cached_command_mgr: Option<CommandManager>,
    cached_rollout_mgr: Option<RolloutManager>,
}

fn has_evidence_type(evidence: &[DeliveryEvidence], evidence_type: EvidenceType) -> bool {
    evidence
        .iter()
        .any(|item| item.evidence_type == evidence_type && item.checksum_valid())
}

impl ProductCoordinator {
    pub fn new(home: PathBuf) -> Self {
        let skip_remote_handshake = std::env::var("AGENTX_SKIP_REMOTE_HANDSHAKE")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        Self {
            home,
            phase: CoordinatorPhase::Uninitialized,
            identity: None,
            config: None,
            skip_remote_handshake,
            cached_identity_bootstrap: None,
            cached_config_store: None,
            cached_lifecycle_supervisor: None,
            cached_registration_flow: None,
            cached_runtime_shell: None,
            cached_install_pipeline: None,
            cached_upgrade_executor: None,
            cached_evidence_store: None,
            cached_platform_client: None,
            cached_system_integration: None,
            cached_delivery_manager: None,
            cached_packager: None,
            cached_watchdog: None,

            cached_conflict_detector: None,
            cached_state_sync: None,
            cached_agent_comm: None,
            cached_memory: None,
            cached_command_mgr: None,
            cached_rollout_mgr: None,
        }
    }

    pub fn set_skip_remote_handshake(&mut self, skip: bool) {
        self.skip_remote_handshake = skip;
    }

    pub fn phase(&self) -> CoordinatorPhase {
        self.phase
    }

    pub fn identity(&self) -> Option<&AgentProductIdentity> {
        self.identity.as_ref()
    }

    pub fn config(&self) -> Option<&AgentXConfig> {
        self.config.as_ref()
    }

    pub fn home(&self) -> &PathBuf {
        &self.home
    }

    fn identity_bootstrap(&mut self) -> &mut IdentityBootstrap {
        if self.cached_identity_bootstrap.is_none() {
            self.cached_identity_bootstrap =
                Some(IdentityBootstrap::new(self.home.join("identity")));
        }
        self.cached_identity_bootstrap.as_mut().unwrap()
    }

    fn config_store(&mut self) -> &mut ConfigStore {
        if self.cached_config_store.is_none() {
            self.cached_config_store = Some(ConfigStore::new(self.home.join("config")));
        }
        self.cached_config_store.as_mut().unwrap()
    }

    fn lifecycle_supervisor(&mut self) -> &mut LifecycleSupervisor {
        if self.cached_lifecycle_supervisor.is_none() {
            self.cached_lifecycle_supervisor = Some(LifecycleSupervisor::new(self.home.clone()));
        }
        self.cached_lifecycle_supervisor.as_mut().unwrap()
    }

    fn registration_flow(&mut self) -> &mut RegistrationFlow {
        if self.cached_registration_flow.is_none() {
            let mut flow = RegistrationFlow::new(self.home.join("registration"));
            flow.set_skip_remote_handshake(self.skip_remote_handshake);
            self.cached_registration_flow = Some(flow);
        }
        self.cached_registration_flow.as_mut().unwrap()
    }

    fn runtime_shell(&mut self) -> &mut RuntimeShell {
        if self.cached_runtime_shell.is_none() {
            self.cached_runtime_shell = Some(RuntimeShell::new(self.home.clone()));
        }
        self.cached_runtime_shell.as_mut().unwrap()
    }

    fn install_pipeline(&mut self) -> &mut InstallPipeline {
        if self.cached_install_pipeline.is_none() {
            self.cached_install_pipeline = Some(InstallPipeline::new(self.home.clone()));
        }
        self.cached_install_pipeline.as_mut().unwrap()
    }

    fn upgrade_executor(&mut self) -> &mut UpgradeExecutor {
        if self.cached_upgrade_executor.is_none() {
            self.cached_upgrade_executor = Some(UpgradeExecutor::new(self.home.join("upgrade")));
        }
        self.cached_upgrade_executor.as_mut().unwrap()
    }

    fn evidence_store(&mut self) -> &mut EvidenceStore {
        if self.cached_evidence_store.is_none() {
            self.cached_evidence_store = Some(EvidenceStore::new(self.home.clone()));
        }
        self.cached_evidence_store.as_mut().unwrap()
    }

    fn platform_client(&mut self) -> &mut PlatformClient {
        if self.cached_platform_client.is_none() {
            self.cached_platform_client = Some(
                PlatformClient::new(self.home.join("platform")).with_retry_strategy(
                    RetryStrategy::ExponentialBackoff {
                        base_ms: 1000,
                        max_retries: 5,
                        max_interval_ms: 60_000,
                    },
                ),
            );
        }
        self.cached_platform_client.as_mut().unwrap()
    }

    #[allow(dead_code)]
    fn system_integration(&mut self) -> &mut SystemIntegration {
        if self.cached_system_integration.is_none() {
            self.cached_system_integration = Some(SystemIntegration::new(self.home.join("system")));
        }
        self.cached_system_integration.as_mut().unwrap()
    }

    #[allow(dead_code)]
    fn delivery_profile(&mut self) -> &mut DeliveryManager {
        if self.cached_delivery_manager.is_none() {
            let mut manager = DeliveryManager::new(self.home.join("delivery"));
            manager.set_skip_remote_handshake(self.skip_remote_handshake);
            self.cached_delivery_manager = Some(manager);
        }
        self.cached_delivery_manager.as_mut().unwrap()
    }

    fn watchdog(&mut self) -> &mut ProcessWatchdog {
        if self.cached_watchdog.is_none() {
            self.cached_watchdog = Some(ProcessWatchdog::new(self.home.join("watchdog")));
        }
        self.cached_watchdog.as_mut().unwrap()
    }



    fn conflict_detector(&mut self) -> &mut InstanceConflictDetector {
        if self.cached_conflict_detector.is_none() {
            self.cached_conflict_detector =
                Some(InstanceConflictDetector::new(self.home.join("conflict")));
        }
        self.cached_conflict_detector.as_mut().unwrap()
    }

    #[allow(dead_code)]
    fn packager(&mut self) -> &mut ReleasePackager {
        if self.cached_packager.is_none() {
            self.cached_packager = Some(ReleasePackager::new(self.home.join("packages")));
        }
        self.cached_packager.as_mut().unwrap()
    }

    fn state_sync(&mut self) -> &mut StateSyncManager {
        if self.cached_state_sync.is_none() {
            self.cached_state_sync = Some(StateSyncManager::new(self.home.join("state_sync")));
        }
        self.cached_state_sync.as_mut().unwrap()
    }

    fn agent_comm(&mut self) -> &mut AgentCommManager {
        if self.cached_agent_comm.is_none() {
            self.cached_agent_comm = Some(AgentCommManager::new(self.home.join("agent_comm")));
        }
        self.cached_agent_comm.as_mut().unwrap()
    }

    fn memory(&mut self) -> &mut MemoryManager {
        if self.cached_memory.is_none() {
            self.cached_memory = Some(MemoryManager::new(self.home.join("memory")));
        }
        self.cached_memory.as_mut().unwrap()
    }

    fn command_mgr(&mut self) -> &mut CommandManager {
        if self.cached_command_mgr.is_none() {
            self.cached_command_mgr = Some(CommandManager::new(self.home.join("command")));
        }
        self.cached_command_mgr.as_mut().unwrap()
    }

    fn rollout_mgr(&mut self) -> &mut RolloutManager {
        if self.cached_rollout_mgr.is_none() {
            self.cached_rollout_mgr = Some(RolloutManager::new(self.home.join("rollout")));
        }
        self.cached_rollout_mgr.as_mut().unwrap()
    }

    pub fn full_install(
        &mut self,
        agent_name: &str,
        version: &str,
    ) -> Result<ProductContext, CoordinatorError> {
        if self.phase != CoordinatorPhase::Uninitialized {
            return Err(CoordinatorError::InvalidPhase {
                current: self.phase,
                required: CoordinatorPhase::Uninitialized,
            });
        }

        self.phase = CoordinatorPhase::Installing;

        let env_results = self.install_pipeline().check_environment();
        let env_fail = env_results.iter().any(|r| r.status == CheckStatus::Fail);
        if env_fail {
            self.phase = CoordinatorPhase::Crashed;
            return Err(CoordinatorError::Install(
                "Environment check failed".to_string(),
            ));
        }

        let identity = {
            let supervisor = self.lifecycle_supervisor();
            let identity = supervisor.install(agent_name, version)?;
            supervisor.save_state()?;
            identity
        };
        self.identity = Some(identity.clone());

        {
            let config = self
                .config_store()
                .init_default(agent_name, &identity.agin)?;
            self.config = Some(config);
        }

        {
            let store = self.evidence_store();
            store.save_evidence(&DeliveryEvidence::new(
                EvidenceType::InstallCompleted,
                &identity.agin,
                version,
                "Full installation completed",
                serde_json::json!({
                    "instance_id": identity.instance_id,
                    "fingerprint": identity.fingerprint,
                    "env_checks": env_results.len(),
                }),
            ))?;
            store.save_audit_entry(&AuditTrailEntry::new(
                &identity.agin,
                "full_install",
                "coordinator",
                Some(format!("v{} installed with env checks", version)),
            ))?;
        }

        self.phase = CoordinatorPhase::Configuring;
        {
            let supervisor = self.lifecycle_supervisor();
            supervisor.configure()?;
            supervisor.save_state()?;
        }

        self.phase = CoordinatorPhase::Activating;
        {
            let supervisor = self.lifecycle_supervisor();
            supervisor.activate()?;
            supervisor.save_state()?;
        }

        {
            let store = self.evidence_store();
            store.save_audit_entry(&AuditTrailEntry::new(
                &identity.agin,
                "activate",
                "coordinator",
                Some("Agent activated after full install".to_string()),
            ))?;
        }

        self.phase = CoordinatorPhase::Starting;

        let ctx = ProductContext {
            home: self.home.to_string_lossy().to_string(),
            agin: identity.agin,
            instance_id: identity.instance_id,
            version: identity.version,
            runtime_mode: RuntimeMode::Standalone,
            platform_endpoint: None,
            organization_id: None,
            fleet_id: None,
        };

        Ok(ctx)
    }

    pub fn start(&mut self, restart_policy: RestartPolicy) -> Result<(), CoordinatorError> {
        if self.phase != CoordinatorPhase::Starting && self.phase != CoordinatorPhase::Stopping {
            if self.phase == CoordinatorPhase::Running {
                return Err(CoordinatorError::AlreadyRunning);
            }
            if self.phase != CoordinatorPhase::Activating && self.phase != CoordinatorPhase::Crashed
            {
                return Err(CoordinatorError::InvalidPhase {
                    current: self.phase,
                    required: CoordinatorPhase::Activating,
                });
            }
        }

        let child_pid = {
            let shell = self.runtime_shell();
            let pid = shell.start(restart_policy)?;
            shell.save_state()?;
            pid
        };

        {
            let supervisor = self.lifecycle_supervisor();
            let _ = supervisor.load_state();
            supervisor.start()?;
            supervisor.save_state()?;
        }

        self.phase = CoordinatorPhase::Running;

        if let Some(ref identity) = self.identity.clone() {
            let store = self.evidence_store();
            store.save_audit_entry(&AuditTrailEntry::new(
                &identity.agin,
                "start",
                "coordinator",
                Some(format!(
                    "Agent started by coordinator, daemon pid: {}",
                    child_pid
                )),
            ))?;
        }

        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), CoordinatorError> {
        if self.phase != CoordinatorPhase::Running {
            return Err(CoordinatorError::NotRunning);
        }

        self.phase = CoordinatorPhase::Stopping;

        {
            let shell = self.runtime_shell();
            shell.stop()?;
            shell.save_state()?;
        }

        {
            let supervisor = self.lifecycle_supervisor();
            let _ = supervisor.load_state();
            supervisor.stop()?;
            supervisor.save_state()?;
        }

        self.phase = CoordinatorPhase::Stopping;

        if let Some(ref identity) = self.identity.clone() {
            let store = self.evidence_store();
            store.save_audit_entry(&AuditTrailEntry::new(
                &identity.agin,
                "stop",
                "coordinator",
                Some("Agent stopped by coordinator".to_string()),
            ))?;
        }

        Ok(())
    }

    pub fn register(
        &mut self,
        organization_id: &str,
        fleet_id: Option<&str>,
        endpoint: &str,
        mode: RuntimeConnectMode,
    ) -> Result<(), CoordinatorError> {
        let identity = self
            .identity
            .clone()
            .ok_or(CoordinatorError::NotInitialized)?;

        let (registered_organization_id, registered_fleet_id, registered_environment) = {
            let flow = self.registration_flow();
            let result = flow.register(
                &identity.agin,
                &identity.issuer,
                &identity.version,
                &identity.fingerprint,
                mode,
                Some(endpoint),
                Some(organization_id),
                fleet_id,
            )?;

            let registered_organization_id = result
                .organization_id
                .clone()
                .unwrap_or_else(|| organization_id.to_string());
            if registered_organization_id != organization_id {
                return Err(CoordinatorError::Registration(
                    RegistrationError::HandshakeFailed(
                        "registered organization_id does not match requested organization_id"
                            .to_string(),
                    ),
                ));
            }
            if let (Some(requested), Some(registered)) = (fleet_id, result.fleet_id.as_deref()) {
                if requested != registered {
                    return Err(CoordinatorError::Registration(
                        RegistrationError::HandshakeFailed(
                            "registered fleet_id does not match requested fleet_id".to_string(),
                        ),
                    ));
                }
            }

            // B1.7：role 从 `AGENTX_DECLARED_ROLE` env 读取（默认 Worker）。
            // B3 接入 EOS 后改为从 `PrincipalClaims.role` 拉取，本地声明仅供 register handshake。
            flow.bind_organization(
                &registered_organization_id,
                &registered_organization_id,
                AgentRole::declared_from_env(),
                "production",
            )?;

            let registered_fleet_id = result
                .fleet_id
                .clone()
                .or_else(|| fleet_id.map(str::to_string));
            if let Some(fid) = registered_fleet_id.as_deref() {
                flow.bind_fleet(fid, fid, &registered_organization_id)?;
            }

            let credential_ref = result.credential_ref.clone().ok_or_else(|| {
                CoordinatorError::Registration(RegistrationError::HandshakeFailed(
                    "platform registration did not return a credential_ref".to_string(),
                ))
            })?;
            flow.connect_platform(
                endpoint,
                &registered_organization_id,
                registered_fleet_id.as_deref(),
                &credential_ref,
            )?;

            (
                registered_organization_id,
                registered_fleet_id,
                result
                    .environment
                    .unwrap_or_else(|| "production".to_string()),
            )
        };

        if let Some(ref mut config) = self.config {
            let flow = RegistrationFlow::new(self.home.join("registration"));
            let registration = flow.load_registration()?;
            let credential_ref = registration.credential_ref.clone().ok_or_else(|| {
                CoordinatorError::Registration(RegistrationError::HandshakeFailed(
                    "registration response missing credential_ref".to_string(),
                ))
            })?;
            config.runtime_mode = match mode {
                RuntimeConnectMode::Standalone => RuntimeMode::Standalone,
                RuntimeConnectMode::PlatformConnected => RuntimeMode::PlatformConnected,
                RuntimeConnectMode::Hybrid => RuntimeMode::Hybrid,
            };
            config.platform_binding = Some(crate::config::PlatformBinding {
                organization_id: registered_organization_id.clone(),
                fleet_id: registered_fleet_id.clone(),
                environment: registered_environment,
                bound_at: Utc::now(),
                api_endpoint: endpoint.to_string(),
                credential_ref: credential_ref.clone(),
            });
        }
        if let Some(ref config) = self.config.clone() {
            let store = self.config_store();
            store.save_config(&config)?;
        }

        {
            let store = self.evidence_store();
            store.save_evidence(&DeliveryEvidence::new(
                EvidenceType::RegistrationCompleted,
                &identity.agin,
                &identity.version,
                "Platform registration completed",
                serde_json::json!({
                    "organization_id": organization_id,
                    "fleet_id": fleet_id,
                    "endpoint": endpoint,
                }),
            ))?;
        }

        Ok(())
    }

    pub fn upgrade(&mut self, to_version: &str) -> Result<(), CoordinatorError> {
        if self.phase != CoordinatorPhase::Running {
            return Err(CoordinatorError::NotRunning);
        }

        self.phase = CoordinatorPhase::Upgrading;

        let identity = self
            .identity
            .clone()
            .ok_or(CoordinatorError::NotInitialized)?;

        {
            let supervisor = self.lifecycle_supervisor();
            let _ = supervisor.load_state();
            supervisor.begin_upgrade()?;
            supervisor.save_state()?;
        }

        let upgrade_completed = {
            let executor = self.upgrade_executor();
            let _plan = executor.create_plan(&identity.version, to_version, None, &[])?;
            let result = executor.execute()?;
            result.status == crate::upgrade::UpgradeStatus::Completed
        };

        if upgrade_completed {
            let supervisor = self.lifecycle_supervisor();
            supervisor.finish_upgrade()?;
            supervisor.save_state()?;

            let store = self.evidence_store();
            store.save_evidence(&DeliveryEvidence::new(
                EvidenceType::UpgradeCompleted,
                &identity.agin,
                to_version,
                "Upgrade completed",
                serde_json::json!({
                    "from_version": identity.version,
                    "to_version": to_version,
                }),
            ))?;

            self.phase = CoordinatorPhase::Running;
        } else {
            self.phase = CoordinatorPhase::Crashed;
        }

        Ok(())
    }

    pub fn rollback(&mut self) -> Result<(), CoordinatorError> {
        let rollback_result = {
            let executor = self.upgrade_executor();
            executor.rollback()?
        };

        if rollback_result.success {
            self.phase = CoordinatorPhase::Running;

            if let Some(ref identity) = self.identity.clone() {
                let store = self.evidence_store();
                store.save_evidence(&DeliveryEvidence::new(
                    EvidenceType::RollbackCompleted,
                    &identity.agin,
                    &rollback_result.to_version,
                    "Rollback completed",
                    serde_json::json!({
                        "from_version": rollback_result.from_version,
                        "to_version": rollback_result.to_version,
                    }),
                ))?;
            }
        }

        Ok(())
    }

    pub fn status(&self) -> CoordinatorStatus {
        let identity = IdentityBootstrap::new(self.home.join("identity"))
            .load()
            .ok();
        let config = ConfigStore::new(self.home.join("config"))
            .load_config()
            .ok();
        let registration = {
            let mut flow = RegistrationFlow::new(self.home.join("registration"));
            flow.set_skip_remote_handshake(self.skip_remote_handshake);
            flow.load_registration().ok()
        };

        let lifecycle_state = {
            let mut s = LifecycleSupervisor::new(self.home.clone());
            let _ = s.load_state();
            s.state().clone()
        };

        let cap_count = CapabilityBootstrap::new(self.home.join("capability"))
            .list_capabilities()
            .len() as u32;

        let evidence_count = EvidenceStore::new(self.home.clone())
            .list_evidence()
            .map(|e| e.len() as u32)
            .unwrap_or(0);

        let uptime_seconds = RuntimeShell::new(self.home.clone()).uptime();

        let watchdog_active = {
            let mut w = ProcessWatchdog::new(self.home.join("watchdog"));
            let _ = w.load_state();
            w.is_running()
        };


        let instance_conflicts = {
            let mut d = InstanceConflictDetector::new(self.home.join("conflict"));
            let _ = d.load_registry();
            d.detect_conflicts().conflicts.len() as u32
        };

        let network_status = {
            let checker = NetworkHealthChecker::new();
            let report = checker.run_checks_sync();
            Some(format!("{:?}", report.overall_status))
        };

        CoordinatorStatus {
            phase: self.phase,
            agin: identity.as_ref().map(|i| i.agin.clone()),
            instance_id: identity.as_ref().map(|i| i.instance_id.clone()),
            version: identity.as_ref().map(|i| i.version.clone()),
            runtime_mode: config
                .as_ref()
                .map(|c| c.runtime_mode)
                .unwrap_or(RuntimeMode::Standalone),
            started_at: lifecycle_state.started_at,
            uptime_seconds,
            restart_count: lifecycle_state.restart_count,
            platform_connected: registration
                .as_ref()
                .map(|r| r.status == crate::registration::RegistrationStatus::Registered)
                .unwrap_or(false),
            organization_id: registration
                .as_ref()
                .and_then(|r| r.organization_id.clone()),
            fleet_id: registration.as_ref().and_then(|r| r.fleet_id.clone()),
            last_heartbeat_at: None,
            capabilities_loaded: cap_count,
            evidence_count,
            watchdog_active,

            instance_conflicts,
            network_status,
        }
    }

    pub fn doctor(&self) -> Result<crate::runtime::DoctorReport, CoordinatorError> {
        let identity = self
            .identity
            .as_ref()
            .ok_or(CoordinatorError::NotInitialized)?;
        let shell = RuntimeShell::new(self.home.clone());
        Ok(shell.run_doctor(&identity.agin, &identity.version))
    }

    pub fn check_network(&self) -> NetworkHealthReport {
        NetworkHealthChecker::new().run_checks_sync()
    }

    pub fn check_conflicts(&self) -> ConflictReport {
        let mut detector = InstanceConflictDetector::new(self.home.join("conflict"));
        let _ = detector.load_registry();
        detector.detect_conflicts()
    }



    pub fn start_watchdog(&mut self) -> Result<(), CoordinatorError> {
        let watchdog = self.watchdog();
        let _ = watchdog.load_state();
        watchdog.start_watch()?;
        Ok(())
    }

    pub fn sync_state(
        &mut self,
        direction: SyncDirection,
        peer: &str,
    ) -> Result<crate::state_sync::SyncRecord, CoordinatorError> {
        let mgr = self.state_sync();
        let _ = mgr.load_state();
        let record = match direction {
            SyncDirection::Push => mgr.sync_push(peer)?,
            SyncDirection::Pull => mgr.sync_pull(peer)?,
            SyncDirection::Bidirectional => mgr.sync_bidirectional(peer)?,
        };
        let _ = mgr.save_state();
        Ok(record)
    }

    pub fn init_comm(&mut self, agent_agin: &str) -> Result<(), CoordinatorError> {
        let mgr = self.agent_comm();
        mgr.init_profile(agent_agin);
        mgr.save_state()?;
        Ok(())
    }

    pub fn comm_report(&mut self) -> CommReport {
        let mgr = self.agent_comm();
        let _ = mgr.load_state();
        mgr.generate_report()
    }

    pub fn init_memory(&mut self, agent_agin: &str) -> Result<(), CoordinatorError> {
        let mgr = self.memory();
        mgr.init_profile(agent_agin);
        mgr.save_state()?;
        Ok(())
    }

    pub async fn store_memory(
        &mut self,
        memory_type: MemoryType,
        key: &str,
        content: &str,
        source: &str,
        priority: MemoryPriority,
    ) -> Result<String, CoordinatorError> {
        let mgr = self.memory();
        let _ = mgr.load_state();
        let entry = MemoryEntry::new(memory_type, key, content, source).with_priority(priority);
        let id = mgr.store(entry).await?;
        mgr.save_state()?;
        Ok(id)
    }

    pub fn memory_report(&mut self) -> MemoryReport {
        let mgr = self.memory();
        let _ = mgr.load_state();
        mgr.generate_report()
    }

    pub fn create_memory_snapshot(&mut self, label: &str) -> Result<String, CoordinatorError> {
        let mgr = self.memory();
        let _ = mgr.load_state();
        let id = mgr.create_snapshot(label)?;
        mgr.save_state()?;
        Ok(id)
    }

    pub fn init_command(&mut self, agent_agin: &str) -> Result<(), CoordinatorError> {
        let mgr = self.command_mgr();
        mgr.init_profile(agent_agin);
        mgr.save_state()?;
        Ok(())
    }

    pub fn enqueue_command(&mut self, cmd: Command) -> Result<String, CoordinatorError> {
        let mgr = self.command_mgr();
        let _ = mgr.load_state();
        let id = mgr.enqueue(cmd)?;
        mgr.save_state()?;
        Ok(id)
    }

    pub fn poll_and_execute(
        &mut self,
    ) -> Result<Option<crate::command::CommandResult>, CoordinatorError> {
        let mgr = self.command_mgr();
        let _ = mgr.load_state();
        let _ = mgr.poll()?;
        let result = mgr.execute_next()?;
        mgr.save_state()?;
        Ok(result)
    }

    pub fn command_report(&mut self) -> CommandReport {
        let mgr = self.command_mgr();
        let _ = mgr.load_state();
        mgr.generate_report()
    }

    pub fn create_rollout(
        &mut self,
        config: RolloutConfig,
        instance_agins: &[String],
    ) -> Result<String, CoordinatorError> {
        let mgr = self.rollout_mgr();
        let _ = mgr.load_state();
        let id = mgr.create_rollout(config, instance_agins);
        mgr.save_state()?;
        Ok(id)
    }

    pub fn start_rollout(&mut self, rollout_id: &str) -> Result<(), CoordinatorError> {
        let mgr = self.rollout_mgr();
        let _ = mgr.load_state();
        mgr.start_rollout(rollout_id)?;
        mgr.save_state()?;
        Ok(())
    }

    pub fn advance_rollout(&mut self, rollout_id: &str) -> Result<u32, CoordinatorError> {
        let mgr = self.rollout_mgr();
        let _ = mgr.load_state();
        let batch = mgr.advance_batch(rollout_id)?;
        mgr.save_state()?;
        Ok(batch)
    }

    pub fn rollout_report(&mut self, rollout_id: &str) -> Result<RolloutReport, CoordinatorError> {
        let mgr = self.rollout_mgr();
        let _ = mgr.load_state();
        let report = mgr.generate_report(rollout_id)?;
        Ok(report)
    }

    pub fn stop_watchdog(&mut self) -> Result<(), CoordinatorError> {
        let watchdog = self.watchdog();
        let _ = watchdog.load_state();
        watchdog.stop_watch()?;
        Ok(())
    }

    pub fn watchdog_report(&mut self) -> crate::watchdog::WatchdogReport {
        let watchdog = self.watchdog();
        let _ = watchdog.load_state();
        watchdog.generate_report()
    }

    pub fn connect_platform(&mut self, base_url: &str) -> Result<(), CoordinatorError> {
        let client = self.platform_client();
        let endpoint = PlatformEndpoint::from_base_url(base_url);
        client.connect(&endpoint)?;
        Ok(())
    }

    pub fn register_instance(
        &mut self,
        agin: &str,
        data_dir: &str,
    ) -> Result<(), CoordinatorError> {
        let detector = self.conflict_detector();
        let _ = detector.load_registry();
        let instance = InstanceInfo::new(agin, data_dir);
        detector.register_local(instance)?;
        Ok(())
    }

    pub fn unregister_instance(&mut self) -> Result<(), CoordinatorError> {
        let detector = self.conflict_detector();
        let _ = detector.load_registry();
        detector.unregister_local()?;
        Ok(())
    }

    pub fn generate_acceptance_report(&mut self) -> Result<AcceptanceReport, CoordinatorError> {
        let identity = self
            .identity
            .clone()
            .ok_or(CoordinatorError::NotInitialized)?;

        let self_check = {
            let pipeline = self.install_pipeline();
            pipeline.run_self_check(&identity.agin)
        };

        let registration = {
            let flow = self.registration_flow();
            flow.load_registration().ok()
        };

        let (health, doctor) = {
            let shell = self.runtime_shell();
            let h = shell.run_health_checks(&identity.agin);
            let d = shell.run_doctor(&identity.agin, &identity.version);
            (h, d)
        };

        let install_ok = has_evidence_type(
            &self.evidence_store().list_evidence()?,
            EvidenceType::InstallCompleted,
        );
        let self_check_ok = self_check.overall_status == CheckStatus::Pass;
        let registration_ok = registration
            .as_ref()
            .map(|r| r.status == crate::registration::RegistrationStatus::Registered)
            .unwrap_or(false)
            && doctor.registration_ok;
        let runtime_ok = health.overall_status == crate::runtime::HealthStatus::Healthy
            && doctor.runtime_ok
            && doctor.runtime_heartbeat_ok;
        let package_ok = doctor.package_manifest_ok;
        let secrets_ok = doctor.credential_security_ok;
        let upgrade_ok = doctor.upgrade_rollback_evidence_ok;
        let rollback_ok = doctor.upgrade_rollback_evidence_ok;
        let safety_ok = doctor.safety_decision_ok;

        let evidence_refs = {
            let store = self.evidence_store();
            let evidence_list = store.list_evidence()?;
            evidence_list
                .iter()
                .map(|e| e.evidence_id.clone())
                .collect()
        };

        let mut issues = Vec::new();
        if !self_check_ok {
            issues.push("Self-check failed".to_string());
        }
        if !registration_ok {
            issues.push("Not registered with platform".to_string());
        }
        if !runtime_ok {
            issues.push("Runtime health check failed".to_string());
        }
        let mut required_blockers: Vec<String> = self_check
            .blockers
            .iter()
            .map(|blocker| format!("{}: {}", blocker.check_name, blocker.message))
            .collect();
        required_blockers.extend(
            doctor
                .blockers
                .iter()
                .map(|blocker| format!("{:?}: {}", blocker.gate, blocker.message)),
        );
        required_blockers.sort();
        required_blockers.dedup();

        let report = AcceptanceReport::generate_complete_with_blockers(
            &identity.agin,
            &identity.version,
            AcceptanceGateStatus {
                install_ok,
                self_check_ok,
                registration_ok,
                runtime_ok,
                package_ok,
                secrets_ok,
                upgrade_ok,
                rollback_ok,
                safety_ok,
            },
            issues,
            evidence_refs,
            required_blockers,
        );

        {
            let store = self.evidence_store();
            store.save_acceptance_report(&report)?;
            store.save_evidence(&DeliveryEvidence::new(
                EvidenceType::DeliveryAccepted,
                &identity.agin,
                &identity.version,
                if report.overall_accepted {
                    "Delivery accepted"
                } else {
                    "Delivery rejected"
                },
                serde_json::to_value(&report).unwrap_or(serde_json::json!({})),
            ))?;
        }

        Ok(report)
    }

    pub fn load(&mut self) -> Result<(), CoordinatorError> {
        let identity = self.identity_bootstrap().load()?;
        self.identity = Some(identity);

        let config = self.config_store().load_config()?;
        self.config = Some(config);

        let lifecycle_state = {
            let supervisor = self.lifecycle_supervisor();
            let _ = supervisor.load_state();
            supervisor.state().clone()
        };

        self.phase = match lifecycle_state.phase {
            LifecyclePhase::Uninitialized => CoordinatorPhase::Uninitialized,
            LifecyclePhase::Installed => CoordinatorPhase::Configuring,
            LifecyclePhase::Configured => CoordinatorPhase::Activating,
            LifecyclePhase::Activated => CoordinatorPhase::Starting,
            LifecyclePhase::Running => CoordinatorPhase::Running,
            LifecyclePhase::Stopped => CoordinatorPhase::Stopping,
            LifecyclePhase::Crashed => CoordinatorPhase::Crashed,
            LifecyclePhase::Upgrading => CoordinatorPhase::Upgrading,
            LifecyclePhase::Decommissioned => CoordinatorPhase::Decommissioned,
        };

        Ok(())
    }

    pub fn clear_caches(&mut self) {
        self.cached_identity_bootstrap = None;
        self.cached_config_store = None;
        self.cached_lifecycle_supervisor = None;
        self.cached_registration_flow = None;
        self.cached_runtime_shell = None;
        self.cached_install_pipeline = None;
        self.cached_upgrade_executor = None;
        self.cached_evidence_store = None;
        self.cached_platform_client = None;
        self.cached_watchdog = None;

        self.cached_conflict_detector = None;
        self.cached_state_sync = None;
        self.cached_agent_comm = None;
        self.cached_memory = None;
        self.cached_command_mgr = None;
        self.cached_rollout_mgr = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_full_install_flow() {
        let dir = tempfile::tempdir().unwrap();
        let mut coordinator = ProductCoordinator::new(dir.path().to_path_buf());

        let ctx = coordinator.full_install("test-agent", "0.1.0").unwrap();
        assert!(ctx.agin.starts_with("agin-"));
        assert_eq!(ctx.version, "0.1.0");
        assert_eq!(coordinator.phase(), CoordinatorPhase::Starting);
    }

    #[test]
    fn test_start_stop_flow() {
        let dir = tempfile::tempdir().unwrap();
        let mut coordinator = ProductCoordinator::new(dir.path().to_path_buf());

        coordinator.full_install("test-agent", "0.1.0").unwrap();
        coordinator.start(RestartPolicy::OnFailure).unwrap();
        assert_eq!(coordinator.phase(), CoordinatorPhase::Running);

        coordinator.stop().unwrap();
    }

    #[test]
    fn test_register_flow_remote_failure_does_not_mark_connected() {
        let dir = tempfile::tempdir().unwrap();
        let mut coordinator = ProductCoordinator::new(dir.path().to_path_buf());
        coordinator.set_skip_remote_handshake(true);

        coordinator.full_install("test-agent", "0.1.0").unwrap();
        let result = coordinator.register(
            "org-1",
            Some("fleet-1"),
            "https://api.example.com",
            RuntimeConnectMode::PlatformConnected,
        );
        assert!(result.is_err());

        let status = coordinator.status();
        assert!(!status.platform_connected);
        assert_eq!(status.organization_id, None);
        assert!(!dir
            .path()
            .join("registration")
            .join("connection.json")
            .exists());
        assert_path_does_not_contain(
            dir.path(),
            &[
                "bearer-token-plaintext-secret",
                "refresh-token-plaintext-secret",
                "api-secret-plaintext-secret",
                "agent-api-key",
                "\"auto\"",
            ],
        );
    }

    fn assert_path_does_not_contain(root: &std::path::Path, needles: &[&str]) {
        let mut stack = vec![root.to_path_buf()];
        while let Some(path) = stack.pop() {
            if path.is_dir() {
                for entry in std::fs::read_dir(&path).unwrap() {
                    stack.push(entry.unwrap().path());
                }
            } else if let Ok(content) = std::fs::read_to_string(&path) {
                for needle in needles {
                    assert!(
                        !content.contains(needle),
                        "{} unexpectedly contained plaintext needle {needle}",
                        path.display()
                    );
                }
            }
        }
    }

    #[test]
    fn test_status_after_install() {
        let dir = tempfile::tempdir().unwrap();
        let mut coordinator = ProductCoordinator::new(dir.path().to_path_buf());

        coordinator.full_install("test-agent", "0.1.0").unwrap();
        let status = coordinator.status();
        assert!(status.agin.is_some());
        assert_eq!(status.version, Some("0.1.0".to_string()));
    }

    #[test]
    fn test_acceptance_report() {
        let dir = tempfile::tempdir().unwrap();
        let mut coordinator = ProductCoordinator::new(dir.path().to_path_buf());

        coordinator.full_install("test-agent", "0.1.0").unwrap();
        let report = coordinator.generate_acceptance_report().unwrap();
        assert!(report.report_id.starts_with("ar-"));
    }

    #[test]
    fn test_coordinator_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();

        {
            let mut coordinator = ProductCoordinator::new(path.clone());
            coordinator.full_install("test-agent", "0.1.0").unwrap();
        }

        let mut coordinator2 = ProductCoordinator::new(path);
        coordinator2.load().unwrap();
        assert!(coordinator2.identity().is_some());
        assert!(coordinator2.identity().unwrap().agin.starts_with("agin-"));
    }

    #[test]
    fn test_double_install_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut coordinator = ProductCoordinator::new(dir.path().to_path_buf());

        coordinator.full_install("test-agent", "0.1.0").unwrap();
        let result = coordinator.full_install("test-agent-2", "0.2.0");
        assert!(result.is_err());
    }
}
