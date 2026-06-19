use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RolloutError {
    #[error("storage error: {0}")]
    Storage(String),
    #[error("rollout not found: {0}")]
    RolloutNotFound(String),
    #[error("invalid strategy: {0}")]
    InvalidStrategy(String),
    #[error("rollout already completed: {0}")]
    AlreadyCompleted(String),
    #[error("rollout paused: {0}")]
    RolloutPaused(String),
    #[error("health check failed: {0}")]
    HealthCheckFailed(String),
    #[error("serialization error: {0}")]
    Serialization(String),
    #[error("canary threshold exceeded: {0}% failures, limit {1}%")]
    CanaryThresholdExceeded(f64, f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RolloutStrategy {
    AllAtOnce,
    Canary,
    Rolling,
    BlueGreen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RolloutPhase {
    Pending,
    PreCheck,
    Deploying,
    Verifying,
    Promoting,
    Completed,
    RolledBack,
    Paused,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InstanceStatus {
    Pending,
    Upgrading,
    Succeeded,
    Failed,
    RolledBack,
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct InstanceRollout {
    pub instance_agin: String,
    pub status: InstanceStatus,
    pub batch: u32,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub previous_version: String,
    pub target_version: String,
    pub error: Option<String>,
    pub health_passed: bool,
}

impl InstanceRollout {
    pub fn new(agin: &str, batch: u32, from: &str, to: &str) -> Self {
        Self {
            instance_agin: agin.to_string(),
            status: InstanceStatus::Pending,
            batch,
            started_at: None,
            completed_at: None,
            previous_version: from.to_string(),
            target_version: to.to_string(),
            error: None,
            health_passed: false,
        }
    }

    pub fn mark_upgrading(&mut self) {
        self.status = InstanceStatus::Upgrading;
        self.started_at = Some(Utc::now());
    }

    pub fn mark_succeeded(&mut self, health_passed: bool) {
        self.status = InstanceStatus::Succeeded;
        self.health_passed = health_passed;
        self.completed_at = Some(Utc::now());
    }

    pub fn mark_failed(&mut self, error: &str) {
        self.status = InstanceStatus::Failed;
        self.error = Some(error.to_string());
        self.completed_at = Some(Utc::now());
    }

    pub fn mark_rolled_back(&mut self) {
        self.status = InstanceStatus::RolledBack;
        self.completed_at = Some(Utc::now());
    }

    pub fn mark_skipped(&mut self) {
        self.status = InstanceStatus::Skipped;
        self.completed_at = Some(Utc::now());
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RolloutConfig {
    pub strategy: RolloutStrategy,
    pub from_version: String,
    pub to_version: String,
    pub canary_percentage: f64,
    pub canary_failure_threshold_pct: f64,
    pub batch_size_pct: f64,
    pub batch_interval_seconds: u64,
    pub health_check_timeout_seconds: u64,
    pub auto_rollback: bool,
    pub max_failure_pct: f64,
    pub require_manual_promote: bool,
}

impl RolloutConfig {
    pub fn canary(from: &str, to: &str) -> Self {
        Self {
            strategy: RolloutStrategy::Canary,
            from_version: from.to_string(),
            to_version: to.to_string(),
            canary_percentage: 5.0,
            canary_failure_threshold_pct: 10.0,
            batch_size_pct: 25.0,
            batch_interval_seconds: 300,
            health_check_timeout_seconds: 120,
            auto_rollback: true,
            max_failure_pct: 20.0,
            require_manual_promote: false,
        }
    }

    pub fn rolling(from: &str, to: &str) -> Self {
        Self {
            strategy: RolloutStrategy::Rolling,
            from_version: from.to_string(),
            to_version: to.to_string(),
            canary_percentage: 0.0,
            canary_failure_threshold_pct: 10.0,
            batch_size_pct: 25.0,
            batch_interval_seconds: 60,
            health_check_timeout_seconds: 120,
            auto_rollback: true,
            max_failure_pct: 20.0,
            require_manual_promote: false,
        }
    }

    pub fn all_at_once(from: &str, to: &str) -> Self {
        Self {
            strategy: RolloutStrategy::AllAtOnce,
            from_version: from.to_string(),
            to_version: to.to_string(),
            canary_percentage: 0.0,
            canary_failure_threshold_pct: 10.0,
            batch_size_pct: 100.0,
            batch_interval_seconds: 0,
            health_check_timeout_seconds: 120,
            auto_rollback: false,
            max_failure_pct: 30.0,
            require_manual_promote: false,
        }
    }

    pub fn blue_green(from: &str, to: &str) -> Self {
        Self {
            strategy: RolloutStrategy::BlueGreen,
            from_version: from.to_string(),
            to_version: to.to_string(),
            canary_percentage: 0.0,
            canary_failure_threshold_pct: 5.0,
            batch_size_pct: 100.0,
            batch_interval_seconds: 0,
            health_check_timeout_seconds: 300,
            auto_rollback: true,
            max_failure_pct: 5.0,
            require_manual_promote: true,
        }
    }

    pub fn with_canary_percentage(mut self, pct: f64) -> Self {
        self.canary_percentage = pct;
        self
    }

    pub fn with_batch_size(mut self, pct: f64) -> Self {
        self.batch_size_pct = pct;
        self
    }

    pub fn with_auto_rollback(mut self, enabled: bool) -> Self {
        self.auto_rollback = enabled;
        self
    }

    pub fn with_max_failure_pct(mut self, pct: f64) -> Self {
        self.max_failure_pct = pct;
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Rollout {
    pub rollout_id: String,
    pub config: RolloutConfig,
    pub phase: RolloutPhase,
    pub current_batch: u32,
    pub total_batches: u32,
    pub instances: Vec<InstanceRollout>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub paused_at: Option<DateTime<Utc>>,
    pub metadata: HashMap<String, String>,
}

impl Rollout {
    pub fn new(config: RolloutConfig, instance_agins: &[String]) -> Self {
        let total_instances = instance_agins.len();
        let total_batches = match config.strategy {
            RolloutStrategy::AllAtOnce => 1,
            RolloutStrategy::BlueGreen => 2,
            RolloutStrategy::Canary => {
                let canary_count = ((total_instances as f64 * config.canary_percentage / 100.0)
                    .ceil() as usize)
                    .max(1);
                let remaining = total_instances.saturating_sub(canary_count);
                let batch_count =
                    ((remaining as f64 * config.batch_size_pct / 100.0).ceil() as usize).max(1);
                1 + ((remaining as f64 / batch_count as f64).ceil() as u32)
            }
            RolloutStrategy::Rolling => {
                let batch_count = ((total_instances as f64 * config.batch_size_pct / 100.0).ceil()
                    as usize)
                    .max(1);
                (total_instances as f64 / batch_count as f64).ceil() as u32
            }
        };

        let instances: Vec<InstanceRollout> = instance_agins
            .iter()
            .map(|agin| InstanceRollout::new(agin, 0, &config.from_version, &config.to_version))
            .collect();

        Self {
            rollout_id: format!("rollout-{}", uuid::Uuid::new_v4()),
            config,
            phase: RolloutPhase::Pending,
            current_batch: 0,
            total_batches,
            instances,
            created_at: Utc::now(),
            started_at: None,
            completed_at: None,
            paused_at: None,
            metadata: HashMap::new(),
        }
    }

    pub fn start(&mut self) {
        self.phase = RolloutPhase::PreCheck;
        self.started_at = Some(Utc::now());
    }

    pub fn pause(&mut self) {
        self.phase = RolloutPhase::Paused;
        self.paused_at = Some(Utc::now());
    }

    pub fn resume(&mut self) {
        self.phase = RolloutPhase::Deploying;
        self.paused_at = None;
    }

    pub fn complete(&mut self) {
        self.phase = RolloutPhase::Completed;
        self.completed_at = Some(Utc::now());
    }

    pub fn fail(&mut self) {
        self.phase = RolloutPhase::Failed;
        self.completed_at = Some(Utc::now());
    }

    pub fn rollback(&mut self) {
        self.phase = RolloutPhase::RolledBack;
        self.completed_at = Some(Utc::now());
    }

    pub fn failure_rate(&self) -> f64 {
        let total = self.instances.len() as f64;
        if total == 0.0 {
            return 0.0;
        }
        let failed = self
            .instances
            .iter()
            .filter(|i| i.status == InstanceStatus::Failed)
            .count() as f64;
        (failed / total) * 100.0
    }

    pub fn success_rate(&self) -> f64 {
        100.0 - self.failure_rate()
    }

    pub fn progress_pct(&self) -> f64 {
        let total = self.instances.len();
        if total == 0 {
            return 100.0;
        }
        let completed = self
            .instances
            .iter()
            .filter(|i| {
                matches!(
                    i.status,
                    InstanceStatus::Succeeded
                        | InstanceStatus::Failed
                        | InstanceStatus::RolledBack
                        | InstanceStatus::Skipped
                )
            })
            .count();
        (completed as f64 / total as f64) * 100.0
    }

    pub fn batch_instances(&self, batch: u32) -> Vec<&InstanceRollout> {
        self.instances.iter().filter(|i| i.batch == batch).collect()
    }

    pub fn assign_batches(&mut self) {
        let total = self.instances.len();
        if total == 0 {
            return;
        }

        match self.config.strategy {
            RolloutStrategy::AllAtOnce => {
                for inst in &mut self.instances {
                    inst.batch = 1;
                }
            }
            RolloutStrategy::BlueGreen => {
                for (i, inst) in self.instances.iter_mut().enumerate() {
                    inst.batch = if i < total / 2 { 1 } else { 2 };
                }
            }
            RolloutStrategy::Canary => {
                let canary_count =
                    ((total as f64 * self.config.canary_percentage / 100.0).ceil() as usize).max(1);
                let batch_size =
                    ((total as f64 * self.config.batch_size_pct / 100.0).ceil() as usize).max(1);

                for (i, inst) in self.instances.iter_mut().enumerate() {
                    if i < canary_count {
                        inst.batch = 1;
                    } else {
                        let remaining_idx = i - canary_count;
                        inst.batch = 2 + (remaining_idx / batch_size) as u32;
                    }
                }
            }
            RolloutStrategy::Rolling => {
                let batch_size =
                    ((total as f64 * self.config.batch_size_pct / 100.0).ceil() as usize).max(1);
                for (i, inst) in self.instances.iter_mut().enumerate() {
                    inst.batch = 1 + (i / batch_size) as u32;
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RolloutReport {
    pub rollout_id: String,
    pub strategy: String,
    pub phase: String,
    pub from_version: String,
    pub to_version: String,
    pub total_instances: u32,
    pub succeeded: u32,
    pub failed: u32,
    pub pending: u32,
    pub upgrading: u32,
    pub rolled_back: u32,
    pub failure_rate_pct: f64,
    pub progress_pct: f64,
    pub current_batch: u32,
    pub total_batches: u32,
}

pub struct RolloutManager {
    storage_path: PathBuf,
    rollouts: Vec<Rollout>,
}

impl RolloutManager {
    pub fn new(storage_path: PathBuf) -> Self {
        Self {
            storage_path,
            rollouts: Vec::new(),
        }
    }

    pub fn load_state(&mut self) -> Result<(), RolloutError> {
        let file = self.storage_path.join("rollouts.json");
        if file.exists() {
            let data =
                std::fs::read_to_string(&file).map_err(|e| RolloutError::Storage(e.to_string()))?;
            self.rollouts = serde_json::from_str(&data)
                .map_err(|e| RolloutError::Serialization(e.to_string()))?;
        }
        Ok(())
    }

    pub fn save_state(&self) -> Result<(), RolloutError> {
        std::fs::create_dir_all(&self.storage_path)
            .map_err(|e| RolloutError::Storage(e.to_string()))?;
        let data = serde_json::to_string_pretty(&self.rollouts)
            .map_err(|e| RolloutError::Serialization(e.to_string()))?;
        std::fs::write(self.storage_path.join("rollouts.json"), data)
            .map_err(|e| RolloutError::Storage(e.to_string()))?;
        Ok(())
    }

    pub fn create_rollout(&mut self, config: RolloutConfig, instance_agins: &[String]) -> String {
        let mut rollout = Rollout::new(config, instance_agins);
        rollout.assign_batches();
        let id = rollout.rollout_id.clone();
        self.rollouts.push(rollout);
        id
    }

    pub fn start_rollout(&mut self, rollout_id: &str) -> Result<(), RolloutError> {
        let rollout = self
            .rollouts
            .iter_mut()
            .find(|r| r.rollout_id == rollout_id)
            .ok_or_else(|| RolloutError::RolloutNotFound(rollout_id.to_string()))?;

        if rollout.phase != RolloutPhase::Pending {
            return Err(RolloutError::InvalidStrategy(format!(
                "rollout in phase {:?}, expected Pending",
                rollout.phase
            )));
        }

        rollout.start();
        rollout.phase = RolloutPhase::Deploying;
        rollout.current_batch = 1;
        Ok(())
    }

    pub fn advance_batch(&mut self, rollout_id: &str) -> Result<u32, RolloutError> {
        let (should_rollback, failure_rate, max_failure, auto_rollback) = {
            let rollout = self
                .rollouts
                .iter()
                .find(|r| r.rollout_id == rollout_id)
                .ok_or_else(|| RolloutError::RolloutNotFound(rollout_id.to_string()))?;

            if rollout.phase == RolloutPhase::Paused {
                return Err(RolloutError::RolloutPaused(rollout_id.to_string()));
            }

            if rollout.phase == RolloutPhase::Completed || rollout.phase == RolloutPhase::RolledBack
            {
                return Err(RolloutError::AlreadyCompleted(rollout_id.to_string()));
            }

            let fr = rollout.failure_rate();
            let max_fr = rollout.config.max_failure_pct;
            let ar = rollout.config.auto_rollback;
            (fr > max_fr, fr, max_fr, ar)
        };

        if should_rollback {
            if auto_rollback {
                self.rollback_rollout(rollout_id)?;
                return Err(RolloutError::HealthCheckFailed(format!(
                    "failure rate {:.1}% exceeds threshold {:.1}%, auto-rollback triggered",
                    failure_rate, max_failure
                )));
            }
            let rollout = self
                .rollouts
                .iter_mut()
                .find(|r| r.rollout_id == rollout_id)
                .unwrap();
            rollout.fail();
            return Err(RolloutError::HealthCheckFailed(format!(
                "failure rate {:.1}% exceeds threshold {:.1}%",
                failure_rate, max_failure
            )));
        }

        let rollout = self
            .rollouts
            .iter_mut()
            .find(|r| r.rollout_id == rollout_id)
            .unwrap();

        if rollout.current_batch >= rollout.total_batches {
            rollout.phase = RolloutPhase::Verifying;
            rollout.complete();
            return Ok(0);
        }

        rollout.current_batch += 1;
        rollout.phase = RolloutPhase::Deploying;
        Ok(rollout.current_batch)
    }

    pub fn pause_rollout(&mut self, rollout_id: &str) -> Result<(), RolloutError> {
        let rollout = self
            .rollouts
            .iter_mut()
            .find(|r| r.rollout_id == rollout_id)
            .ok_or_else(|| RolloutError::RolloutNotFound(rollout_id.to_string()))?;
        rollout.pause();
        Ok(())
    }

    pub fn resume_rollout(&mut self, rollout_id: &str) -> Result<(), RolloutError> {
        let rollout = self
            .rollouts
            .iter_mut()
            .find(|r| r.rollout_id == rollout_id)
            .ok_or_else(|| RolloutError::RolloutNotFound(rollout_id.to_string()))?;

        if rollout.phase != RolloutPhase::Paused {
            return Err(RolloutError::InvalidStrategy(
                "rollout not paused".to_string(),
            ));
        }
        rollout.resume();
        Ok(())
    }

    pub fn rollback_rollout(&mut self, rollout_id: &str) -> Result<(), RolloutError> {
        let rollout = self
            .rollouts
            .iter_mut()
            .find(|r| r.rollout_id == rollout_id)
            .ok_or_else(|| RolloutError::RolloutNotFound(rollout_id.to_string()))?;

        for inst in &mut rollout.instances {
            if inst.status == InstanceStatus::Succeeded {
                inst.mark_rolled_back();
            }
        }

        rollout.rollback();
        Ok(())
    }

    pub fn update_instance(
        &mut self,
        rollout_id: &str,
        instance_agin: &str,
        status: InstanceStatus,
        error: Option<&str>,
    ) -> Result<(), RolloutError> {
        let rollout = self
            .rollouts
            .iter_mut()
            .find(|r| r.rollout_id == rollout_id)
            .ok_or_else(|| RolloutError::RolloutNotFound(rollout_id.to_string()))?;

        let inst = rollout
            .instances
            .iter_mut()
            .find(|i| i.instance_agin == instance_agin)
            .ok_or_else(|| RolloutError::RolloutNotFound(instance_agin.to_string()))?;

        match status {
            InstanceStatus::Upgrading => inst.mark_upgrading(),
            InstanceStatus::Succeeded => inst.mark_succeeded(true),
            InstanceStatus::Failed => inst.mark_failed(error.unwrap_or("unknown error")),
            InstanceStatus::RolledBack => inst.mark_rolled_back(),
            InstanceStatus::Skipped => inst.mark_skipped(),
            InstanceStatus::Pending => {
                inst.status = InstanceStatus::Pending;
            }
        }

        Ok(())
    }

    pub fn check_canary_health(&self, rollout_id: &str) -> Result<bool, RolloutError> {
        let rollout = self
            .rollouts
            .iter()
            .find(|r| r.rollout_id == rollout_id)
            .ok_or_else(|| RolloutError::RolloutNotFound(rollout_id.to_string()))?;

        if rollout.config.strategy != RolloutStrategy::Canary {
            return Ok(true);
        }

        let canary_instances: Vec<&InstanceRollout> = rollout.batch_instances(1);
        if canary_instances.is_empty() {
            return Ok(true);
        }

        let completed: Vec<&&InstanceRollout> = canary_instances
            .iter()
            .filter(|i| matches!(i.status, InstanceStatus::Succeeded | InstanceStatus::Failed))
            .collect();

        if completed.is_empty() {
            return Ok(true);
        }

        let failed_count = completed
            .iter()
            .filter(|i| i.status == InstanceStatus::Failed)
            .count();
        let failure_pct = (failed_count as f64 / completed.len() as f64) * 100.0;

        if failure_pct > rollout.config.canary_failure_threshold_pct {
            return Err(RolloutError::CanaryThresholdExceeded(
                failure_pct,
                rollout.config.canary_failure_threshold_pct,
            ));
        }

        Ok(true)
    }

    pub fn get_rollout(&self, rollout_id: &str) -> Option<&Rollout> {
        self.rollouts.iter().find(|r| r.rollout_id == rollout_id)
    }

    pub fn list_rollouts(&self) -> &[Rollout] {
        &self.rollouts
    }

    pub fn generate_report(&self, rollout_id: &str) -> Result<RolloutReport, RolloutError> {
        let rollout = self
            .rollouts
            .iter()
            .find(|r| r.rollout_id == rollout_id)
            .ok_or_else(|| RolloutError::RolloutNotFound(rollout_id.to_string()))?;

        Ok(RolloutReport {
            rollout_id: rollout.rollout_id.clone(),
            strategy: format!("{:?}", rollout.config.strategy).to_lowercase(),
            phase: format!("{:?}", rollout.phase).to_lowercase(),
            from_version: rollout.config.from_version.clone(),
            to_version: rollout.config.to_version.clone(),
            total_instances: rollout.instances.len() as u32,
            succeeded: rollout
                .instances
                .iter()
                .filter(|i| i.status == InstanceStatus::Succeeded)
                .count() as u32,
            failed: rollout
                .instances
                .iter()
                .filter(|i| i.status == InstanceStatus::Failed)
                .count() as u32,
            pending: rollout
                .instances
                .iter()
                .filter(|i| i.status == InstanceStatus::Pending)
                .count() as u32,
            upgrading: rollout
                .instances
                .iter()
                .filter(|i| i.status == InstanceStatus::Upgrading)
                .count() as u32,
            rolled_back: rollout
                .instances
                .iter()
                .filter(|i| i.status == InstanceStatus::RolledBack)
                .count() as u32,
            failure_rate_pct: rollout.failure_rate(),
            progress_pct: rollout.progress_pct(),
            current_batch: rollout.current_batch,
            total_batches: rollout.total_batches,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile;

    fn make_agins(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("agent-{}", i)).collect()
    }

    #[test]
    fn test_rollout_config_canary() {
        let config = RolloutConfig::canary("1.0.0", "2.0.0");
        assert_eq!(config.strategy, RolloutStrategy::Canary);
        assert_eq!(config.from_version, "1.0.0");
        assert_eq!(config.to_version, "2.0.0");
    }

    #[test]
    fn test_rollout_config_rolling() {
        let config = RolloutConfig::rolling("1.0.0", "2.0.0")
            .with_batch_size(10.0)
            .with_auto_rollback(true)
            .with_max_failure_pct(15.0);
        assert_eq!(config.strategy, RolloutStrategy::Rolling);
        assert_eq!(config.batch_size_pct, 10.0);
        assert!(config.auto_rollback);
        assert_eq!(config.max_failure_pct, 15.0);
    }

    #[test]
    fn test_instance_rollout_lifecycle() {
        let mut inst = InstanceRollout::new("agent-1", 1, "1.0.0", "2.0.0");
        assert_eq!(inst.status, InstanceStatus::Pending);

        inst.mark_upgrading();
        assert_eq!(inst.status, InstanceStatus::Upgrading);

        inst.mark_succeeded(true);
        assert_eq!(inst.status, InstanceStatus::Succeeded);
        assert!(inst.health_passed);
    }

    #[test]
    fn test_instance_rollout_failure() {
        let mut inst = InstanceRollout::new("agent-1", 1, "1.0.0", "2.0.0");
        inst.mark_upgrading();
        inst.mark_failed("timeout");
        assert_eq!(inst.status, InstanceStatus::Failed);
        assert_eq!(inst.error, Some("timeout".to_string()));
    }

    #[test]
    fn test_rollout_creation_canary() {
        let config = RolloutConfig::canary("1.0.0", "2.0.0").with_canary_percentage(20.0);
        let agins = make_agins(20);
        let rollout = Rollout::new(config, &agins);

        assert_eq!(rollout.phase, RolloutPhase::Pending);
        assert_eq!(rollout.instances.len(), 20);
        assert!(rollout.total_batches > 1);
    }

    #[test]
    fn test_rollout_assign_batches_all_at_once() {
        let config = RolloutConfig::all_at_once("1.0.0", "2.0.0");
        let agins = make_agins(10);
        let mut rollout = Rollout::new(config, &agins);
        rollout.assign_batches();

        assert!(rollout.instances.iter().all(|i| i.batch == 1));
    }

    #[test]
    fn test_rollout_assign_batches_rolling() {
        let config = RolloutConfig::rolling("1.0.0", "2.0.0").with_batch_size(25.0);
        let agins = make_agins(10);
        let mut rollout = Rollout::new(config, &agins);
        rollout.assign_batches();

        let batch1 = rollout.batch_instances(1);
        let batch2 = rollout.batch_instances(2);
        assert!(!batch1.is_empty());
        assert!(!batch2.is_empty());
    }

    #[test]
    fn test_rollout_progress() {
        let config = RolloutConfig::all_at_once("1.0.0", "2.0.0");
        let agins = make_agins(4);
        let mut rollout = Rollout::new(config, &agins);

        rollout.instances[0].mark_succeeded(true);
        rollout.instances[1].mark_succeeded(true);
        assert_eq!(rollout.progress_pct(), 50.0);
    }

    #[test]
    fn test_rollout_failure_rate() {
        let config = RolloutConfig::all_at_once("1.0.0", "2.0.0");
        let agins = make_agins(10);
        let mut rollout = Rollout::new(config, &agins);

        rollout.instances[0].mark_failed("err");
        rollout.instances[1].mark_failed("err");
        assert_eq!(rollout.failure_rate(), 20.0);
    }

    #[test]
    fn test_create_and_start_rollout() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = RolloutManager::new(dir.path().to_path_buf());

        let config = RolloutConfig::rolling("1.0.0", "2.0.0");
        let agins = make_agins(10);
        let id = mgr.create_rollout(config, &agins);

        mgr.start_rollout(&id).unwrap();
        let rollout = mgr.get_rollout(&id).unwrap();
        assert_eq!(rollout.phase, RolloutPhase::Deploying);
        assert_eq!(rollout.current_batch, 1);
    }

    #[test]
    fn test_advance_batch() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = RolloutManager::new(dir.path().to_path_buf());

        let config = RolloutConfig::rolling("1.0.0", "2.0.0").with_batch_size(25.0);
        let agins = make_agins(10);
        let id = mgr.create_rollout(config, &agins);
        mgr.start_rollout(&id).unwrap();

        let next = mgr.advance_batch(&id).unwrap();
        assert!(next > 1);
    }

    #[test]
    fn test_pause_and_resume() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = RolloutManager::new(dir.path().to_path_buf());

        let config = RolloutConfig::rolling("1.0.0", "2.0.0");
        let agins = make_agins(5);
        let id = mgr.create_rollout(config, &agins);
        mgr.start_rollout(&id).unwrap();

        mgr.pause_rollout(&id).unwrap();
        assert_eq!(mgr.get_rollout(&id).unwrap().phase, RolloutPhase::Paused);

        mgr.resume_rollout(&id).unwrap();
        assert_eq!(mgr.get_rollout(&id).unwrap().phase, RolloutPhase::Deploying);
    }

    #[test]
    fn test_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = RolloutManager::new(dir.path().to_path_buf());

        let config = RolloutConfig::all_at_once("1.0.0", "2.0.0");
        let agins = make_agins(3);
        let id = mgr.create_rollout(config, &agins);
        mgr.start_rollout(&id).unwrap();

        mgr.update_instance(&id, "agent-0", InstanceStatus::Succeeded, None)
            .unwrap();
        mgr.update_instance(&id, "agent-1", InstanceStatus::Succeeded, None)
            .unwrap();

        mgr.rollback_rollout(&id).unwrap();
        let rollout = mgr.get_rollout(&id).unwrap();
        assert_eq!(rollout.phase, RolloutPhase::RolledBack);
    }

    #[test]
    fn test_update_instance() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = RolloutManager::new(dir.path().to_path_buf());

        let config = RolloutConfig::all_at_once("1.0.0", "2.0.0");
        let agins = make_agins(3);
        let id = mgr.create_rollout(config, &agins);

        mgr.update_instance(&id, "agent-0", InstanceStatus::Upgrading, None)
            .unwrap();
        mgr.update_instance(&id, "agent-0", InstanceStatus::Succeeded, None)
            .unwrap();

        let rollout = mgr.get_rollout(&id).unwrap();
        assert_eq!(rollout.instances[0].status, InstanceStatus::Succeeded);
    }

    #[test]
    fn test_canary_health_check() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = RolloutManager::new(dir.path().to_path_buf());

        let config = RolloutConfig::canary("1.0.0", "2.0.0").with_canary_percentage(50.0);
        let agins = make_agins(4);
        let id = mgr.create_rollout(config, &agins);

        mgr.update_instance(&id, "agent-0", InstanceStatus::Succeeded, None)
            .unwrap();
        mgr.update_instance(&id, "agent-1", InstanceStatus::Succeeded, None)
            .unwrap();

        let healthy = mgr.check_canary_health(&id).unwrap();
        assert!(healthy);
    }

    #[test]
    fn test_canary_health_check_failure() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = RolloutManager::new(dir.path().to_path_buf());

        let config = RolloutConfig::canary("1.0.0", "2.0.0")
            .with_canary_percentage(50.0)
            .with_max_failure_pct(50.0);
        let agins = make_agins(4);
        let id = mgr.create_rollout(config, &agins);

        mgr.update_instance(&id, "agent-0", InstanceStatus::Failed, Some("crash"))
            .unwrap();
        mgr.update_instance(&id, "agent-1", InstanceStatus::Succeeded, None)
            .unwrap();

        let result = mgr.check_canary_health(&id);
        assert!(result.is_err());
    }

    #[test]
    fn test_generate_report() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = RolloutManager::new(dir.path().to_path_buf());

        let config = RolloutConfig::rolling("1.0.0", "2.0.0");
        let agins = make_agins(5);
        let id = mgr.create_rollout(config, &agins);
        mgr.start_rollout(&id).unwrap();

        mgr.update_instance(&id, "agent-0", InstanceStatus::Succeeded, None)
            .unwrap();

        let report = mgr.generate_report(&id).unwrap();
        assert_eq!(report.total_instances, 5);
        assert_eq!(report.succeeded, 1);
        assert_eq!(report.strategy, "rolling");
    }

    #[test]
    fn test_state_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = RolloutManager::new(dir.path().to_path_buf());

        let config = RolloutConfig::rolling("1.0.0", "2.0.0");
        let agins = make_agins(3);
        mgr.create_rollout(config, &agins);
        mgr.save_state().unwrap();

        let mut mgr2 = RolloutManager::new(dir.path().to_path_buf());
        mgr2.load_state().unwrap();
        assert_eq!(mgr2.list_rollouts().len(), 1);
    }
}
