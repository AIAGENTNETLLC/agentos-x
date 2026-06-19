use crate::config::ConfigStore;
use crate::identity::{AgentProductIdentity, IdentityBootstrap, IdentityError};
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LifecyclePhase {
    Uninitialized,
    Installed,
    Configured,
    Activated,
    Running,
    Stopped,
    Crashed,
    Upgrading,
    Decommissioned,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LifecycleState {
    pub phase: LifecyclePhase,
    pub identity_agin: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub stopped_at: Option<DateTime<Utc>>,
    pub restart_count: u32,
    pub last_error: Option<String>,
    pub updated_at: DateTime<Utc>,
}

impl Default for LifecycleState {
    fn default() -> Self {
        Self {
            phase: LifecyclePhase::Uninitialized,
            identity_agin: None,
            started_at: None,
            stopped_at: None,
            restart_count: 0,
            last_error: None,
            updated_at: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LifecycleEvent {
    pub event_type: LifecycleEventType,
    pub phase_from: LifecyclePhase,
    pub phase_to: LifecyclePhase,
    pub timestamp: DateTime<Utc>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleEventType {
    Install,
    Configure,
    Activate,
    Start,
    Stop,
    Restart,
    Crash,
    Upgrade,
    Rollback,
    Decommission,
}

#[derive(Debug, thiserror::Error)]
pub enum LifecycleError {
    #[error("invalid transition: {from:?} -> {to:?}")]
    InvalidTransition {
        from: LifecyclePhase,
        to: LifecyclePhase,
    },
    #[error("identity error: {0}")]
    Identity(#[from] IdentityError),
    #[error("config error: {0}")]
    Config(#[from] crate::config::ConfigError),
    #[error("already running")]
    AlreadyRunning,
    #[error("not running")]
    NotRunning,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}

pub struct LifecycleSupervisor {
    storage_path: PathBuf,
    identity_bootstrap: IdentityBootstrap,
    config_store: ConfigStore,
    state: LifecycleState,
    event_log: Vec<LifecycleEvent>,
}

impl LifecycleSupervisor {
    pub fn new(storage_path: PathBuf) -> Self {
        let identity_path = storage_path.join("identity");
        let config_path = storage_path.join("config");
        Self {
            storage_path: storage_path.clone(),
            identity_bootstrap: IdentityBootstrap::new(identity_path),
            config_store: ConfigStore::new(config_path),
            state: LifecycleState::default(),
            event_log: Vec::new(),
        }
    }

    pub fn state(&self) -> &LifecycleState {
        &self.state
    }

    pub fn event_log(&self) -> &[LifecycleEvent] {
        &self.event_log
    }

    pub fn phase(&self) -> LifecyclePhase {
        self.state.phase
    }

    fn transition(
        &mut self,
        to: LifecyclePhase,
        event_type: LifecycleEventType,
        detail: Option<String>,
    ) {
        let from = self.state.phase;
        self.event_log.push(LifecycleEvent {
            event_type,
            phase_from: from,
            phase_to: to,
            timestamp: Utc::now(),
            detail: detail.clone(),
        });
        self.state.phase = to;
        self.state.updated_at = Utc::now();
        if detail.is_some() {
            self.state.last_error = detail;
        }
    }

    fn validate_transition(&self, to: LifecyclePhase) -> Result<(), LifecycleError> {
        let valid = match (&self.state.phase, &to) {
            (LifecyclePhase::Uninitialized, LifecyclePhase::Installed) => true,
            (LifecyclePhase::Installed, LifecyclePhase::Configured) => true,
            (LifecyclePhase::Installed, LifecyclePhase::Uninitialized) => true,
            (LifecyclePhase::Configured, LifecyclePhase::Activated) => true,
            (LifecyclePhase::Configured, LifecyclePhase::Installed) => true,
            (LifecyclePhase::Activated, LifecyclePhase::Running) => true,
            (LifecyclePhase::Activated, LifecyclePhase::Configured) => true,
            (LifecyclePhase::Running, LifecyclePhase::Stopped) => true,
            (LifecyclePhase::Running, LifecyclePhase::Crashed) => true,
            (LifecyclePhase::Running, LifecyclePhase::Upgrading) => true,
            (LifecyclePhase::Stopped, LifecyclePhase::Running) => true,
            (LifecyclePhase::Stopped, LifecyclePhase::Decommissioned) => true,
            (LifecyclePhase::Crashed, LifecyclePhase::Running) => true,
            (LifecyclePhase::Crashed, LifecyclePhase::Stopped) => true,
            (LifecyclePhase::Upgrading, LifecyclePhase::Running) => true,
            (LifecyclePhase::Upgrading, LifecyclePhase::Crashed) => true,
            (LifecyclePhase::Upgrading, LifecyclePhase::Stopped) => true,
            (LifecyclePhase::Decommissioned, _) => false,
            _ => false,
        };
        if !valid {
            return Err(LifecycleError::InvalidTransition {
                from: self.state.phase,
                to,
            });
        }
        Ok(())
    }

    pub fn install(
        &mut self,
        agent_name: &str,
        version: &str,
    ) -> Result<AgentProductIdentity, LifecycleError> {
        self.validate_transition(LifecyclePhase::Installed)?;
        let result = self.identity_bootstrap.bootstrap(agent_name, version)?;
        self.state.identity_agin = Some(result.identity.agin.clone());
        self.config_store
            .init_default(agent_name, &result.identity.agin)?;
        self.transition(LifecyclePhase::Installed, LifecycleEventType::Install, None);
        Ok(result.identity)
    }

    pub fn configure(&mut self) -> Result<(), LifecycleError> {
        self.validate_transition(LifecyclePhase::Configured)?;
        self.transition(
            LifecyclePhase::Configured,
            LifecycleEventType::Configure,
            None,
        );
        Ok(())
    }

    pub fn activate(&mut self) -> Result<(), LifecycleError> {
        self.validate_transition(LifecyclePhase::Activated)?;
        let mut identity = self.identity_bootstrap.load()?;
        identity.activate();
        self.identity_bootstrap.save(&identity)?;
        self.transition(
            LifecyclePhase::Activated,
            LifecycleEventType::Activate,
            None,
        );
        Ok(())
    }

    pub fn start(&mut self) -> Result<(), LifecycleError> {
        self.validate_transition(LifecyclePhase::Running)?;
        self.state.started_at = Some(Utc::now());
        self.state.restart_count += 1;
        self.state.stopped_at = None;
        self.transition(LifecyclePhase::Running, LifecycleEventType::Start, None);
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), LifecycleError> {
        self.validate_transition(LifecyclePhase::Stopped)?;
        self.state.stopped_at = Some(Utc::now());
        self.transition(LifecyclePhase::Stopped, LifecycleEventType::Stop, None);
        Ok(())
    }

    pub fn restart(&mut self) -> Result<(), LifecycleError> {
        if self.state.phase != LifecyclePhase::Running
            && self.state.phase != LifecyclePhase::Crashed
        {
            return Err(LifecycleError::NotRunning);
        }
        self.state.stopped_at = Some(Utc::now());
        self.transition(LifecyclePhase::Stopped, LifecycleEventType::Stop, None);
        self.state.started_at = Some(Utc::now());
        self.state.restart_count += 1;
        self.state.stopped_at = None;
        self.transition(LifecyclePhase::Running, LifecycleEventType::Restart, None);
        Ok(())
    }

    pub fn report_crash(&mut self, error: String) -> Result<(), LifecycleError> {
        self.transition(
            LifecyclePhase::Crashed,
            LifecycleEventType::Crash,
            Some(error),
        );
        Ok(())
    }

    pub fn begin_upgrade(&mut self) -> Result<(), LifecycleError> {
        self.validate_transition(LifecyclePhase::Upgrading)?;
        self.transition(LifecyclePhase::Upgrading, LifecycleEventType::Upgrade, None);
        Ok(())
    }

    pub fn finish_upgrade(&mut self) -> Result<(), LifecycleError> {
        self.validate_transition(LifecyclePhase::Running)?;
        self.state.started_at = Some(Utc::now());
        self.transition(LifecyclePhase::Running, LifecycleEventType::Upgrade, None);
        Ok(())
    }

    pub fn decommission(&mut self) -> Result<(), LifecycleError> {
        self.validate_transition(LifecyclePhase::Decommissioned)?;
        self.transition(
            LifecyclePhase::Decommissioned,
            LifecycleEventType::Decommission,
            None,
        );
        Ok(())
    }

    pub fn ensure_ready_to_start(&mut self) -> Result<(), LifecycleError> {
        match self.state.phase {
            LifecyclePhase::Uninitialized => {
                return Err(LifecycleError::InvalidTransition {
                    from: LifecyclePhase::Uninitialized,
                    to: LifecyclePhase::Running,
                });
            }
            LifecyclePhase::Installed => {
                self.configure()?;
                self.activate()?;
            }
            LifecyclePhase::Configured => {
                self.activate()?;
            }
            LifecyclePhase::Activated | LifecyclePhase::Stopped | LifecyclePhase::Crashed => {
                // Already ready, no action needed
            }
            LifecyclePhase::Running => {
                // Already running
            }
            LifecyclePhase::Upgrading => {
                return Err(LifecycleError::InvalidTransition {
                    from: LifecyclePhase::Upgrading,
                    to: LifecyclePhase::Running,
                });
            }
            LifecyclePhase::Decommissioned => {
                return Err(LifecycleError::InvalidTransition {
                    from: LifecyclePhase::Decommissioned,
                    to: LifecyclePhase::Running,
                });
            }
        }
        Ok(())
    }

    pub fn load_state(&mut self) -> Result<(), LifecycleError> {
        let state_path = self.storage_path.join("lifecycle_state.json");
        if state_path.exists() {
            let data = std::fs::read_to_string(&state_path)?;
            self.state = serde_json::from_str(&data)?;
        }
        Ok(())
    }

    pub fn save_state(&self) -> Result<(), LifecycleError> {
        std::fs::create_dir_all(&self.storage_path)?;
        let state_path = self.storage_path.join("lifecycle_state.json");
        let data = serde_json::to_string_pretty(&self.state)?;
        std::fs::write(state_path, data)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lifecycle_full_flow() {
        let dir = tempfile::tempdir().unwrap();
        let mut supervisor = LifecycleSupervisor::new(dir.path().to_path_buf());

        assert_eq!(supervisor.phase(), LifecyclePhase::Uninitialized);

        let identity = supervisor.install("test-agent", "0.1.0").unwrap();
        assert_eq!(supervisor.phase(), LifecyclePhase::Installed);
        assert!(identity.agin.starts_with("agin-"));

        supervisor.configure().unwrap();
        assert_eq!(supervisor.phase(), LifecyclePhase::Configured);

        supervisor.activate().unwrap();
        assert_eq!(supervisor.phase(), LifecyclePhase::Activated);

        supervisor.start().unwrap();
        assert_eq!(supervisor.phase(), LifecyclePhase::Running);

        supervisor.stop().unwrap();
        assert_eq!(supervisor.phase(), LifecyclePhase::Stopped);
    }

    #[test]
    fn test_lifecycle_invalid_transition() {
        let dir = tempfile::tempdir().unwrap();
        let mut supervisor = LifecycleSupervisor::new(dir.path().to_path_buf());
        let result = supervisor.start();
        assert!(result.is_err());
    }

    #[test]
    fn test_lifecycle_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut supervisor = LifecycleSupervisor::new(dir.path().to_path_buf());
        supervisor.install("test-agent", "0.1.0").unwrap();
        supervisor.configure().unwrap();
        supervisor.activate().unwrap();
        supervisor.start().unwrap();
        supervisor.restart().unwrap();
        assert_eq!(supervisor.phase(), LifecyclePhase::Running);
        assert_eq!(supervisor.state().restart_count, 2);
    }

    #[test]
    fn test_lifecycle_crash_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let mut supervisor = LifecycleSupervisor::new(dir.path().to_path_buf());
        supervisor.install("test-agent", "0.1.0").unwrap();
        supervisor.configure().unwrap();
        supervisor.activate().unwrap();
        supervisor.start().unwrap();
        supervisor.report_crash("OOM".to_string()).unwrap();
        assert_eq!(supervisor.phase(), LifecyclePhase::Crashed);
        supervisor.restart().unwrap();
        assert_eq!(supervisor.phase(), LifecyclePhase::Running);
    }

    #[test]
    fn test_lifecycle_state_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        {
            let mut supervisor = LifecycleSupervisor::new(path.clone());
            supervisor.install("test-agent", "0.1.0").unwrap();
            supervisor.configure().unwrap();
            supervisor.activate().unwrap();
            supervisor.start().unwrap();
            supervisor.save_state().unwrap();
        }
        let mut supervisor2 = LifecycleSupervisor::new(path);
        supervisor2.load_state().unwrap();
        assert_eq!(supervisor2.phase(), LifecyclePhase::Running);
    }
}
