use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WatchdogState {
    Inactive,
    Watching,
    Restarting,
    Failed,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BackoffStrategy {
    Fixed {
        interval_ms: u64,
    },
    Linear {
        base_ms: u64,
        increment_ms: u64,
    },
    Exponential {
        base_ms: u64,
        multiplier: u64,
        max_interval_ms: u64,
    },
}

impl Default for BackoffStrategy {
    fn default() -> Self {
        Self::Exponential {
            base_ms: 1000,
            multiplier: 2,
            max_interval_ms: 60_000,
        }
    }
}

impl BackoffStrategy {
    pub fn compute_delay(&self, attempt: u32) -> std::time::Duration {
        match self {
            Self::Fixed { interval_ms } => std::time::Duration::from_millis(*interval_ms),
            Self::Linear {
                base_ms,
                increment_ms,
            } => {
                let delay = base_ms.saturating_add(increment_ms.saturating_mul(attempt as u64));
                std::time::Duration::from_millis(delay)
            }
            Self::Exponential {
                base_ms,
                multiplier,
                max_interval_ms,
            } => {
                let delay = base_ms.saturating_mul(multiplier.saturating_pow(attempt));
                let capped = delay.min(*max_interval_ms);
                std::time::Duration::from_millis(capped)
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WatchdogConfig {
    pub max_restarts: u32,
    pub restart_window_secs: u64,
    pub backoff: BackoffStrategy,
    pub pid_file: String,
    pub crash_report_dir: String,
    pub health_check_interval_ms: u64,
    pub health_check_timeout_ms: u64,
}

impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            max_restarts: 5,
            restart_window_secs: 300,
            backoff: BackoffStrategy::default(),
            pid_file: "agentx.pid".to_string(),
            crash_report_dir: "crash_reports".to_string(),
            health_check_interval_ms: 10_000,
            health_check_timeout_ms: 5_000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProcessInfo {
    pub pid: u32,
    pub started_at: DateTime<Utc>,
    pub restart_count: u32,
    pub last_restart_at: Option<DateTime<Utc>>,
    pub state: WatchdogState,
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CrashRecord {
    pub crash_id: String,
    pub pid: u32,
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
    pub occurred_at: DateTime<Utc>,
    pub restart_attempt: u32,
    pub backoff_delay_ms: u64,
    pub recovered: bool,
}

impl CrashRecord {
    pub fn new(
        pid: u32,
        exit_code: Option<i32>,
        signal: Option<String>,
        restart_attempt: u32,
        backoff_delay_ms: u64,
    ) -> Self {
        Self {
            crash_id: format!("crash-{}", uuid::Uuid::new_v4()),
            pid,
            exit_code,
            signal,
            occurred_at: Utc::now(),
            restart_attempt,
            backoff_delay_ms,
            recovered: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WatchdogReport {
    pub state: WatchdogState,
    pub process: Option<ProcessInfo>,
    pub total_restarts: u32,
    pub recent_crashes: Vec<CrashRecord>,
    pub is_healthy: bool,
    pub recommendations: Vec<String>,
    pub reported_at: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum WatchdogError {
    #[error("process not running")]
    NotRunning,
    #[error("process already running: pid {0}")]
    AlreadyRunning(u32),
    #[error("restart limit exceeded: {0}/{1}")]
    RestartLimitExceeded(u32, u32),
    #[error("pid file error: {0}")]
    PidFileError(String),
    #[error("crash report error: {0}")]
    CrashReportError(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}

pub struct ProcessWatchdog {
    storage_path: PathBuf,
    config: WatchdogConfig,
    process: Option<ProcessInfo>,
    crash_history: Vec<CrashRecord>,
}

impl ProcessWatchdog {
    pub fn new(storage_path: PathBuf) -> Self {
        Self {
            storage_path,
            config: WatchdogConfig::default(),
            process: None,
            crash_history: Vec::new(),
        }
    }

    pub fn with_config(mut self, config: WatchdogConfig) -> Self {
        self.config = config;
        self
    }

    pub fn state(&self) -> WatchdogState {
        self.process
            .as_ref()
            .map(|p| p.state)
            .unwrap_or(WatchdogState::Inactive)
    }

    pub fn process(&self) -> Option<&ProcessInfo> {
        self.process.as_ref()
    }

    pub fn is_running(&self) -> bool {
        self.process
            .as_ref()
            .map(|p| p.state == WatchdogState::Watching)
            .unwrap_or(false)
    }

    pub fn start_watch(&mut self) -> Result<(), WatchdogError> {
        if self.process.is_some() {
            let pid = self.process.as_ref().unwrap().pid;
            return Err(WatchdogError::AlreadyRunning(pid));
        }

        let pid = std::process::id();
        self.process = Some(ProcessInfo {
            pid,
            started_at: Utc::now(),
            restart_count: 0,
            last_restart_at: None,
            state: WatchdogState::Watching,
            exit_code: None,
            signal: None,
        });

        self.write_pid_file(pid)?;
        self.save_state()?;
        Ok(())
    }

    pub fn stop_watch(&mut self) -> Result<(), WatchdogError> {
        if self.process.is_none() {
            return Err(WatchdogError::NotRunning);
        }

        self.process.as_mut().unwrap().state = WatchdogState::Stopped;
        self.remove_pid_file()?;
        self.save_state()?;
        self.process = None;
        Ok(())
    }

    pub fn record_crash(
        &mut self,
        exit_code: Option<i32>,
        signal: Option<String>,
    ) -> Result<CrashRecord, WatchdogError> {
        let pid = self.process.as_ref().map(|p| p.pid).unwrap_or(0);
        let restart_count = self.process.as_ref().map(|p| p.restart_count).unwrap_or(0);

        let backoff_delay = self.config.backoff.compute_delay(restart_count);
        let backoff_ms = backoff_delay.as_millis() as u64;

        let crash = CrashRecord::new(pid, exit_code, signal, restart_count, backoff_ms);
        self.crash_history.push(crash.clone());

        if let Some(ref mut proc) = self.process {
            proc.state = WatchdogState::Restarting;
            proc.exit_code = exit_code;
            proc.signal = crash.signal.clone();
        }

        self.save_crash_report(&crash)?;
        self.save_state()?;
        Ok(crash)
    }

    pub fn attempt_restart(&mut self) -> Result<(), WatchdogError> {
        let restart_count = self.process.as_ref().map(|p| p.restart_count).unwrap_or(0);

        if restart_count >= self.config.max_restarts {
            if let Some(ref mut proc) = self.process {
                proc.state = WatchdogState::Failed;
            }
            self.save_state()?;
            return Err(WatchdogError::RestartLimitExceeded(
                restart_count,
                self.config.max_restarts,
            ));
        }

        let window_start =
            Utc::now() - chrono::Duration::seconds(self.config.restart_window_secs as i64);
        let recent_crashes = self
            .crash_history
            .iter()
            .filter(|c| c.occurred_at > window_start)
            .count() as u32;

        if recent_crashes >= self.config.max_restarts {
            if let Some(ref mut proc) = self.process {
                proc.state = WatchdogState::Failed;
            }
            self.save_state()?;
            return Err(WatchdogError::RestartLimitExceeded(
                recent_crashes,
                self.config.max_restarts,
            ));
        }

        if let Some(ref mut proc) = self.process {
            proc.restart_count += 1;
            proc.last_restart_at = Some(Utc::now());
            proc.pid = std::process::id();
            proc.started_at = Utc::now();
            proc.state = WatchdogState::Watching;
            proc.exit_code = None;
            proc.signal = None;
        }

        self.write_pid_file(std::process::id())?;
        self.save_state()?;
        Ok(())
    }

    pub fn mark_recovered(&mut self, crash_id: &str) {
        if let Some(crash) = self
            .crash_history
            .iter_mut()
            .find(|c| c.crash_id == crash_id)
        {
            crash.recovered = true;
        }
    }

    pub fn check_process_alive(&self) -> bool {
        if let Some(ref proc) = self.process {
            let pid_file = self.storage_path.join(&self.config.pid_file);
            if pid_file.exists() {
                if let Ok(content) = fs::read_to_string(&pid_file) {
                    if let Ok(file_pid) = content.trim().parse::<u32>() {
                        return file_pid == proc.pid;
                    }
                }
            }
            false
        } else {
            false
        }
    }

    pub fn generate_report(&self) -> WatchdogReport {
        let window_start =
            Utc::now() - chrono::Duration::seconds(self.config.restart_window_secs as i64);
        let recent_crashes: Vec<CrashRecord> = self
            .crash_history
            .iter()
            .filter(|c| c.occurred_at > window_start)
            .cloned()
            .collect();

        let is_healthy = self
            .process
            .as_ref()
            .map(|p| p.state == WatchdogState::Watching)
            .unwrap_or(false)
            && recent_crashes.len() < self.config.max_restarts as usize;

        let mut recommendations = Vec::new();
        if !is_healthy {
            if recent_crashes.len() >= self.config.max_restarts as usize {
                recommendations.push(
                    "Restart limit exceeded. Check crash reports for root cause.".to_string(),
                );
            }
            if self.process.is_none() {
                recommendations.push("Process not running. Start the watchdog.".to_string());
            }
        }
        if self.crash_history.len() > 10 {
            recommendations.push(
                "High crash count detected. Consider investigating stability issues.".to_string(),
            );
        }

        WatchdogReport {
            state: self.state(),
            process: self.process.clone(),
            total_restarts: self.process.as_ref().map(|p| p.restart_count).unwrap_or(0),
            recent_crashes,
            is_healthy,
            recommendations,
            reported_at: Utc::now(),
        }
    }

    fn write_pid_file(&self, pid: u32) -> Result<(), WatchdogError> {
        let pid_path = self.storage_path.join(&self.config.pid_file);
        fs::create_dir_all(&self.storage_path)
            .map_err(|e| WatchdogError::PidFileError(format!("cannot create dir: {}", e)))?;
        let mut file = fs::File::create(&pid_path)
            .map_err(|e| WatchdogError::PidFileError(format!("cannot create pid file: {}", e)))?;
        write!(file, "{}", pid)
            .map_err(|e| WatchdogError::PidFileError(format!("cannot write pid: {}", e)))?;
        Ok(())
    }

    fn remove_pid_file(&self) -> Result<(), WatchdogError> {
        let pid_path = self.storage_path.join(&self.config.pid_file);
        if pid_path.exists() {
            fs::remove_file(&pid_path).map_err(|e| {
                WatchdogError::PidFileError(format!("cannot remove pid file: {}", e))
            })?;
        }
        Ok(())
    }

    fn save_crash_report(&self, crash: &CrashRecord) -> Result<(), WatchdogError> {
        let crash_dir = self.storage_path.join(&self.config.crash_report_dir);
        fs::create_dir_all(&crash_dir)
            .map_err(|e| WatchdogError::CrashReportError(format!("cannot create dir: {}", e)))?;
        let path = crash_dir.join(format!("{}.json", crash.crash_id));
        let data = serde_json::to_string_pretty(crash)?;
        fs::write(path, data)?;
        Ok(())
    }

    fn state_path(&self) -> PathBuf {
        self.storage_path.join("watchdog_state.json")
    }

    pub fn save_state(&self) -> Result<(), WatchdogError> {
        fs::create_dir_all(&self.storage_path)?;
        let state = WatchdogStateData {
            process: self.process.clone(),
            crash_history: self.crash_history.clone(),
        };
        let data = serde_json::to_string_pretty(&state)?;
        fs::write(self.state_path(), data)?;
        Ok(())
    }

    pub fn load_state(&mut self) -> Result<(), WatchdogError> {
        let path = self.state_path();
        if path.exists() {
            let data = fs::read_to_string(&path)?;
            let state: WatchdogStateData = serde_json::from_str(&data)?;
            self.process = state.process;
            self.crash_history = state.crash_history;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WatchdogStateData {
    process: Option<ProcessInfo>,
    crash_history: Vec<CrashRecord>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_watchdog_start_stop() {
        let dir = tempfile::tempdir().unwrap();
        let mut watchdog = ProcessWatchdog::new(dir.path().to_path_buf());
        watchdog.start_watch().unwrap();
        assert!(watchdog.is_running());
        assert_eq!(watchdog.state(), WatchdogState::Watching);

        let pid_path = dir.path().join("agentx.pid");
        assert!(pid_path.exists());

        watchdog.stop_watch().unwrap();
        assert!(!watchdog.is_running());
        assert!(!pid_path.exists());
    }

    #[test]
    fn test_watchdog_double_start() {
        let dir = tempfile::tempdir().unwrap();
        let mut watchdog = ProcessWatchdog::new(dir.path().to_path_buf());
        watchdog.start_watch().unwrap();
        let result = watchdog.start_watch();
        assert!(result.is_err());
    }

    #[test]
    fn test_watchdog_not_running_stop() {
        let dir = tempfile::tempdir().unwrap();
        let mut watchdog = ProcessWatchdog::new(dir.path().to_path_buf());
        let result = watchdog.stop_watch();
        assert!(result.is_err());
    }

    #[test]
    fn test_record_crash() {
        let dir = tempfile::tempdir().unwrap();
        let mut watchdog = ProcessWatchdog::new(dir.path().to_path_buf());
        watchdog.start_watch().unwrap();

        let crash = watchdog
            .record_crash(Some(1), Some("SIGTERM".to_string()))
            .unwrap();
        assert!(crash.crash_id.starts_with("crash-"));
        assert_eq!(crash.exit_code, Some(1));
        assert_eq!(crash.signal, Some("SIGTERM".to_string()));
        assert_eq!(watchdog.state(), WatchdogState::Restarting);
    }

    #[test]
    fn test_attempt_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut watchdog = ProcessWatchdog::new(dir.path().to_path_buf());
        watchdog.start_watch().unwrap();
        watchdog.record_crash(Some(1), None).unwrap();
        watchdog.attempt_restart().unwrap();
        assert_eq!(watchdog.state(), WatchdogState::Watching);
        assert_eq!(watchdog.process.unwrap().restart_count, 1);
    }

    #[test]
    fn test_restart_limit() {
        let dir = tempfile::tempdir().unwrap();
        let config = WatchdogConfig {
            max_restarts: 2,
            ..WatchdogConfig::default()
        };
        let mut watchdog = ProcessWatchdog::new(dir.path().to_path_buf()).with_config(config);
        watchdog.start_watch().unwrap();

        for _ in 0..3 {
            watchdog.record_crash(Some(1), None).unwrap();
            let _ = watchdog.attempt_restart();
        }

        assert_eq!(watchdog.state(), WatchdogState::Failed);
    }

    #[test]
    fn test_mark_recovered() {
        let dir = tempfile::tempdir().unwrap();
        let mut watchdog = ProcessWatchdog::new(dir.path().to_path_buf());
        watchdog.start_watch().unwrap();
        let crash = watchdog.record_crash(Some(1), None).unwrap();
        watchdog.mark_recovered(&crash.crash_id);
        assert!(watchdog.crash_history[0].recovered);
    }

    #[test]
    fn test_generate_report() {
        let dir = tempfile::tempdir().unwrap();
        let mut watchdog = ProcessWatchdog::new(dir.path().to_path_buf());
        watchdog.start_watch().unwrap();
        let report = watchdog.generate_report();
        assert!(report.is_healthy);
        assert_eq!(report.state, WatchdogState::Watching);
    }

    #[test]
    fn test_backoff_fixed() {
        let strategy = BackoffStrategy::Fixed { interval_ms: 2000 };
        assert_eq!(
            strategy.compute_delay(0),
            std::time::Duration::from_millis(2000)
        );
        assert_eq!(
            strategy.compute_delay(5),
            std::time::Duration::from_millis(2000)
        );
    }

    #[test]
    fn test_backoff_linear() {
        let strategy = BackoffStrategy::Linear {
            base_ms: 1000,
            increment_ms: 500,
        };
        assert_eq!(
            strategy.compute_delay(0),
            std::time::Duration::from_millis(1000)
        );
        assert_eq!(
            strategy.compute_delay(1),
            std::time::Duration::from_millis(1500)
        );
        assert_eq!(
            strategy.compute_delay(3),
            std::time::Duration::from_millis(2500)
        );
    }

    #[test]
    fn test_backoff_exponential() {
        let strategy = BackoffStrategy::Exponential {
            base_ms: 1000,
            multiplier: 2,
            max_interval_ms: 30_000,
        };
        assert_eq!(
            strategy.compute_delay(0),
            std::time::Duration::from_millis(1000)
        );
        assert_eq!(
            strategy.compute_delay(1),
            std::time::Duration::from_millis(2000)
        );
        assert_eq!(
            strategy.compute_delay(2),
            std::time::Duration::from_millis(4000)
        );
        assert_eq!(
            strategy.compute_delay(5),
            std::time::Duration::from_millis(30000)
        );
    }

    #[test]
    fn test_state_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();

        {
            let mut watchdog = ProcessWatchdog::new(path.clone());
            watchdog.start_watch().unwrap();
            watchdog.record_crash(Some(1), None).unwrap();
        }

        let mut watchdog2 = ProcessWatchdog::new(path);
        watchdog2.load_state().unwrap();
        assert!(watchdog2.process.is_some());
        assert_eq!(watchdog2.crash_history.len(), 1);
    }
}
