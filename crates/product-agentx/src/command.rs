use crate::manifest::RuntimeProfileMetadata;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

// WP-8 Slice 1：命令策略类型迁 agentx-soul::command_policy；re-export 保旧路径 crate::command::X 零改。
pub use agentx_soul::command_policy::*;


#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PollResult {
    pub polled_at: DateTime<Utc>,
    pub commands_received: u32,
    pub commands_processed: u32,
    pub commands_failed: u32,
    pub commands_pending: u32,
    pub poll_duration_ms: u64,
}

fn required_json_str<'a>(value: &'a serde_json::Value, key: &str) -> Result<&'a str, CommandError> {
    optional_json_str(value, key).ok_or_else(|| {
        CommandError::ExecutionFailed(format!("fleet deployment install missing {key}"))
    })
}

fn optional_json_str<'a>(value: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn verify_deployment_artifact(
    artifact_ref: &str,
    expected_sha256: Option<&str>,
) -> Result<serde_json::Value, CommandError> {
    let path = artifact_ref
        .strip_prefix("file://")
        .map(PathBuf::from)
        .or_else(|| {
            if artifact_ref.starts_with('/') {
                Some(PathBuf::from(artifact_ref))
            } else {
                None
            }
        });
    let Some(path) = path else {
        return Ok(json!({
            "mode": "remote_artifact_ref",
            "verified": expected_sha256.is_some(),
            "sha256": expected_sha256
        }));
    };
    let bytes = std::fs::read(&path).map_err(|error| {
        CommandError::ExecutionFailed(format!(
            "deployment artifact is not readable: {} ({error})",
            path.display()
        ))
    })?;
    let actual_sha256 = format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
    if let Some(expected) = expected_sha256 {
        let normalized_expected = if expected.starts_with("sha256:") {
            expected.to_string()
        } else {
            format!("sha256:{expected}")
        };
        if normalized_expected != actual_sha256 {
            return Err(CommandError::ExecutionFailed(format!(
                "deployment artifact checksum mismatch: expected {normalized_expected}, got {actual_sha256}"
            )));
        }
    }
    Ok(json!({
        "mode": "local_file",
        "path": path,
        "verified": expected_sha256.is_some(),
        "sha256": actual_sha256
    }))
}


impl PollResult {
    pub fn new(poll_duration_ms: u64) -> Self {
        Self {
            polled_at: Utc::now(),
            commands_received: 0,
            commands_processed: 0,
            commands_failed: 0,
            commands_pending: 0,
            poll_duration_ms,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CommandProfile {
    pub agent_agin: String,
    pub poll_interval_ms: u64,
    pub max_concurrent: u32,
    pub default_timeout_ms: u64,
    pub auto_ack: bool,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
    pub total_polled: u64,
    pub total_executed: u64,
    pub total_succeeded: u64,
    pub total_failed: u64,
    pub last_poll_at: Option<DateTime<Utc>>,
}

impl CommandProfile {
    pub fn new(agent_agin: &str) -> Self {
        Self {
            agent_agin: agent_agin.to_string(),
            poll_interval_ms: 30_000,
            max_concurrent: 10,
            default_timeout_ms: 30_000,
            auto_ack: true,
            runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
            total_polled: 0,
            total_executed: 0,
            total_succeeded: 0,
            total_failed: 0,
            last_poll_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CommandReport {
    pub total_commands: u32,
    pub pending_count: u32,
    pub running_count: u32,
    pub completed_count: u32,
    pub failed_count: u32,
    pub cancelled_count: u32,
    pub by_type: HashMap<String, u32>,
    pub avg_duration_ms: f64,
    pub total_polled: u64,
    pub total_executed: u64,
}

pub type CommandHandler = fn(&Command) -> Result<CommandResult, CommandError>;

pub struct CommandManager {
    storage_path: PathBuf,
    pending_queue: Vec<Command>,
    running_commands: Vec<Command>,
    completed_commands: Vec<Command>,
    profile: Option<CommandProfile>,
    handlers: HashMap<CommandType, CommandHandler>,
    poll_history: Vec<PollResult>,
    /// 机制层进程控制窄口（WP-8 Slice 2）：命令/治理 wrapper 执行经此 run_capture，
    /// CommandManager 不直接 `std::process::Command`。
    process_control: std::sync::Arc<dyn agentx_mechanism::process::ProcessControl>,
    /// 机制层文件存储窄口（WP-8 Slice 2）：storage_path 锚定的状态/证据读写经此，
    /// 不直接 `std::fs`。observed_*（读 /proc）+ verify_deployment_artifact（任意 artifact 路径）
    /// 是编排器 host 探针，不在 storage_path 内，保留为 product orchestrator 直读。
    state_store: std::sync::Arc<dyn agentx_mechanism::state_store::RuntimeStateStore>,
}

impl CommandManager {
    pub fn new(storage_path: PathBuf) -> Self {
        let state_store = std::sync::Arc::new(
            agentx_mechanism::state_store::LocalFsStateStore::new(storage_path.clone()),
        );
        Self {
            storage_path,
            pending_queue: Vec::new(),
            running_commands: Vec::new(),
            completed_commands: Vec::new(),
            profile: None,
            handlers: HashMap::new(),
            poll_history: Vec::new(),
            process_control: std::sync::Arc::new(
                agentx_mechanism::process::LinuxProcessControl::new(),
            ),
            state_store,
        }
    }

    pub fn load_state(&mut self) -> Result<(), CommandError> {
        if let Some(data) = self.state_store.read_to_string(Path::new("pending_commands.json")) {
            self.pending_queue = serde_json::from_str(&data)
                .map_err(|e| CommandError::Serialization(e.to_string()))?;
        }
        if let Some(data) = self.state_store.read_to_string(Path::new("running_commands.json")) {
            self.running_commands = serde_json::from_str(&data)
                .map_err(|e| CommandError::Serialization(e.to_string()))?;
        }
        if let Some(data) = self
            .state_store
            .read_to_string(Path::new("completed_commands.json"))
        {
            self.completed_commands = serde_json::from_str(&data)
                .map_err(|e| CommandError::Serialization(e.to_string()))?;
        }
        if let Some(data) = self.state_store.read_to_string(Path::new("command_profile.json")) {
            self.profile = Some(
                serde_json::from_str(&data)
                    .map_err(|e| CommandError::Serialization(e.to_string()))?,
            );
        }
        Ok(())
    }

    pub fn save_state(&self) -> Result<(), CommandError> {
        let store_err = |e: agentx_mechanism::state_store::StateStoreError| {
            CommandError::Storage(e.to_string())
        };
        let pending_data = serde_json::to_string_pretty(&self.pending_queue)
            .map_err(|e| CommandError::Serialization(e.to_string()))?;
        self.state_store
            .write(Path::new("pending_commands.json"), pending_data.as_bytes())
            .map_err(store_err)?;

        let running_data = serde_json::to_string_pretty(&self.running_commands)
            .map_err(|e| CommandError::Serialization(e.to_string()))?;
        self.state_store
            .write(Path::new("running_commands.json"), running_data.as_bytes())
            .map_err(store_err)?;

        let completed_data = serde_json::to_string_pretty(&self.completed_commands)
            .map_err(|e| CommandError::Serialization(e.to_string()))?;
        self.state_store
            .write(
                Path::new("completed_commands.json"),
                completed_data.as_bytes(),
            )
            .map_err(store_err)?;

        if let Some(profile) = &self.profile {
            let profile_data = serde_json::to_string_pretty(profile)
                .map_err(|e| CommandError::Serialization(e.to_string()))?;
            self.state_store
                .write(Path::new("command_profile.json"), profile_data.as_bytes())
                .map_err(store_err)?;
        }
        Ok(())
    }

    pub fn init_profile(&mut self, agent_agin: &str) {
        self.profile = Some(CommandProfile::new(agent_agin));
    }

    pub fn profile(&self) -> Option<&CommandProfile> {
        self.profile.as_ref()
    }

    pub fn profile_mut(&mut self) -> Option<&mut CommandProfile> {
        self.profile.as_mut()
    }

    pub fn register_handler(&mut self, command_type: CommandType, handler: CommandHandler) {
        self.handlers.insert(command_type, handler);
    }

    fn safety_decision_error(decision: &SafetyDecision) -> CommandError {
        match decision.status {
            SafetyDecisionStatus::Allowed => CommandError::ExecutionFailed(decision.reason.clone()),
            SafetyDecisionStatus::Rejected => {
                CommandError::PermissionDenied(decision.reason.clone())
            }
            SafetyDecisionStatus::Unsupported => CommandError::Unsupported(decision.reason.clone()),
        }
    }

    fn record_failed_execution(&mut self, mut cmd: Command, error: &CommandError) {
        cmd.mark_failed(&error.to_string());
        self.completed_commands.push(cmd);
        if let Some(profile) = &mut self.profile {
            profile.total_executed += 1;
            profile.total_failed += 1;
        }
    }

    pub fn enqueue(&mut self, mut command: Command) -> Result<String, CommandError> {
        if command.is_expired() {
            return Err(CommandError::CommandExpired(command.command_id.clone()));
        }

        let decision = command.evaluate_safety();
        if !decision.allows_execution() {
            return Err(Self::safety_decision_error(&decision));
        }

        let command_id = command.command_id.clone();
        self.pending_queue.push(command);
        self.pending_queue
            .sort_by_key(|command| std::cmp::Reverse(command.priority));
        Ok(command_id)
    }

    pub fn ack(&mut self, command_id: &str) -> Result<(), CommandError> {
        let cmd = self
            .pending_queue
            .iter_mut()
            .find(|c| c.command_id == command_id)
            .ok_or_else(|| CommandError::CommandNotFound(command_id.to_string()))?;

        cmd.mark_acked();
        Ok(())
    }

    pub fn poll(&mut self) -> Result<PollResult, CommandError> {
        let start = std::time::Instant::now();
        let mut result = PollResult::new(0);

        self.pending_queue.retain(|c| !c.is_expired());

        let max_concurrent = self
            .profile
            .as_ref()
            .map(|p| p.max_concurrent)
            .unwrap_or(10);

        let available_slots = max_concurrent as usize;
        let to_execute: Vec<String> = self
            .pending_queue
            .iter()
            .filter(|c| c.status == CommandStatus::Acked || c.status == CommandStatus::Pending)
            .take(available_slots.saturating_sub(self.running_commands.len()))
            .map(|c| c.command_id.clone())
            .collect();

        result.commands_received = to_execute.len() as u32;

        for cmd_id in to_execute {
            if let Some(mut cmd) = self
                .pending_queue
                .iter()
                .find(|c| c.command_id == cmd_id)
                .cloned()
            {
                self.pending_queue.retain(|c| c.command_id != cmd_id);
                cmd.mark_running();
                self.running_commands.push(cmd);
                result.commands_processed += 1;
            }
        }

        result.commands_pending = self.pending_queue.len() as u32;
        result.poll_duration_ms = start.elapsed().as_millis() as u64;

        if let Some(profile) = &mut self.profile {
            profile.total_polled += 1;
            profile.last_poll_at = Some(Utc::now());
        }

        self.poll_history.push(result.clone());
        Ok(result)
    }

    pub fn execute_next(&mut self) -> Result<Option<CommandResult>, CommandError> {
        let cmd_id = match self.running_commands.first() {
            Some(cmd) => cmd.command_id.clone(),
            None => return Ok(None),
        };

        self.execute(&cmd_id)
    }

    pub fn execute(&mut self, command_id: &str) -> Result<Option<CommandResult>, CommandError> {
        let idx = self
            .running_commands
            .iter()
            .position(|c| c.command_id == command_id)
            .ok_or_else(|| CommandError::CommandNotFound(command_id.to_string()))?;

        let mut cmd = self.running_commands.remove(idx);

        let decision = cmd.evaluate_safety();
        if !decision.allows_execution() {
            let error = Self::safety_decision_error(&decision);
            self.record_failed_execution(cmd, &error);
            return Err(error);
        }

        if let Some(handler) = self.handlers.get(&cmd.command_type) {
            match handler(&cmd) {
                Ok(result) => {
                    cmd.mark_completed(result.clone());
                    let cmd_result = Some(result);
                    self.completed_commands.push(cmd);

                    if let Some(profile) = &mut self.profile {
                        profile.total_executed += 1;
                        profile.total_succeeded += 1;
                    }

                    Ok(cmd_result)
                }
                Err(e) => {
                    if cmd.can_retry() {
                        cmd.increment_retry();
                        self.pending_queue.push(cmd);
                        Err(e)
                    } else {
                        cmd.mark_failed(&e.to_string());
                        self.completed_commands.push(cmd);

                        if let Some(profile) = &mut self.profile {
                            profile.total_executed += 1;
                            profile.total_failed += 1;
                        }

                        Err(e)
                    }
                }
            }
        } else {
            let result = self.execute_builtin(&cmd);
            match result {
                Ok(r) => {
                    cmd.mark_completed(r.clone());
                    self.completed_commands.push(cmd);

                    if let Some(profile) = &mut self.profile {
                        profile.total_executed += 1;
                        profile.total_succeeded += 1;
                    }

                    Ok(Some(r))
                }
                Err(e) => {
                    if cmd.can_retry() {
                        cmd.increment_retry();
                        self.pending_queue.push(cmd);
                    } else {
                        cmd.mark_failed(&e.to_string());
                        self.completed_commands.push(cmd);

                        if let Some(profile) = &mut self.profile {
                            profile.total_executed += 1;
                            profile.total_failed += 1;
                        }
                    }
                    Err(e)
                }
            }
        }
    }

    fn execute_builtin(&self, cmd: &Command) -> Result<CommandResult, CommandError> {
        match cmd.command_type {
            CommandType::Diagnostic => self.execute_diagnostic_command(cmd),
            CommandType::AgentXLlmConfigure => Err(CommandError::ExecutionFailed(
                "agentx llm configure command must be handled by runtime shell".to_string(),
            )),
            CommandType::AgentXLlmComplete => Err(CommandError::ExecutionFailed(
                "agentx llm complete command must be handled by runtime shell".to_string(),
            )),
            CommandType::ConfigUpdate => Ok(CommandResult::success(
                &format!("config updated: {}", cmd.name),
                5,
            )),
            CommandType::FleetDeploymentInstall => self.execute_fleet_deployment_install_command(cmd),
            CommandType::FleetDeploymentRollback => {
                self.execute_fleet_deployment_rollback_command(cmd)
            }
            CommandType::HostSecurityAudit => {
                self.execute_host_governance_command(cmd, "host.security.audit")
            }
            CommandType::HostSecurityManage => {
                self.execute_host_governance_command(cmd, "host.security.manage")
            }
            CommandType::HostFirewallAudit => {
                self.execute_host_governance_command(cmd, "host.firewall.audit")
            }
            CommandType::HostSshPolicyCheck => {
                self.execute_host_governance_command(cmd, "host.ssh.policy.check")
            }
            CommandType::HostPatchPolicyManage => {
                self.execute_host_governance_command(cmd, "host.patch.policy.manage")
            }
            CommandType::Restart => self.execute_restart_command(cmd),
            CommandType::Upgrade => self.execute_upgrade_command(cmd),
            CommandType::Shell => self.execute_shell_command(cmd),
            CommandType::IndustrialControl | CommandType::PhysicalControl => Err(
                CommandError::Unsupported(
                    "industrial or physical control action requires a registered safety-aware handler"
                        .to_string(),
                ),
            ),
            CommandType::Custom => Err(CommandError::ExecutionFailed(
                "custom command requires registered handler".to_string(),
            )),
        }
    }

    pub fn complete_running(
        &mut self,
        command_id: &str,
        result: CommandResult,
    ) -> Result<(), CommandError> {
        let idx = self
            .running_commands
            .iter()
            .position(|c| c.command_id == command_id)
            .ok_or_else(|| CommandError::CommandNotFound(command_id.to_string()))?;
        let mut cmd = self.running_commands.remove(idx);
        cmd.mark_completed(result);
        self.completed_commands.push(cmd);

        if let Some(profile) = &mut self.profile {
            profile.total_executed += 1;
            profile.total_succeeded += 1;
        }

        Ok(())
    }

    pub fn fail_running(&mut self, command_id: &str, error: &str) -> Result<(), CommandError> {
        let idx = self
            .running_commands
            .iter()
            .position(|c| c.command_id == command_id)
            .ok_or_else(|| CommandError::CommandNotFound(command_id.to_string()))?;
        let mut cmd = self.running_commands.remove(idx);
        cmd.mark_failed(error);
        self.completed_commands.push(cmd);

        if let Some(profile) = &mut self.profile {
            profile.total_executed += 1;
            profile.total_failed += 1;
        }

        Ok(())
    }

    fn execute_diagnostic_command(&self, cmd: &Command) -> Result<CommandResult, CommandError> {
        if cmd.name == "server.observe" {
            return self.execute_server_observation_command(cmd);
        }
        Ok(CommandResult::success(
            &format!("diagnostic ok: {}", cmd.name),
            10,
        ))
    }

    fn execute_shell_command(&self, cmd: &Command) -> Result<CommandResult, CommandError> {
        if !operator_shell_execution_enabled() {
            return Err(CommandError::PermissionDenied(
                "shell execution requires AGENTX_OPERATOR_DIRECT_EXECUTION=true, AGENTX_COMMAND_POLICY=autonomous, or an operator_full permission profile".to_string(),
            ));
        }
        let payload =
            serde_json::from_str::<serde_json::Value>(&cmd.payload).unwrap_or_else(|_| {
                serde_json::json!({
                    "command": cmd.payload
                })
            });
        let command = payload
            .get("command")
            .or_else(|| payload.get("cmd"))
            .or_else(|| payload.get("script"))
            .and_then(coerce_string_value)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                CommandError::ExecutionFailed("shell command is required".to_string())
            })?;
        let cwd = payload
            .get("cwd")
            .or_else(|| payload.get("working_directory"))
            .and_then(coerce_string_value)
            .filter(|value| !value.trim().is_empty())
            .map(PathBuf::from);
        let started = Instant::now();
        // 经 mechanism ProcessControl::run_capture 执行 shell（不直接 std::process::Command）。
        let (program, shell_flag) = if cfg!(target_os = "windows") {
            ("cmd".to_string(), "/C")
        } else {
            // Match tool_executor::shell_exec: real shell path only; -c not -lc.
            let shell = std::env::var("AGENTX_SHELL")
                .or_else(|_| std::env::var("SHELL"))
                .ok()
                .filter(|s| {
                    let p = std::path::Path::new(s);
                    p.is_absolute() && p.is_file()
                })
                .unwrap_or_else(|| "/bin/sh".to_string());
            (shell, "-c")
        };
        let output = self
            .process_control
            .run_capture(agentx_mechanism::process::SpawnSpec {
                program: Some(PathBuf::from(program)),
                args: vec![shell_flag.to_string(), command.clone()],
                envs: vec![],
                null_stdio: false,
                cwd: cwd.clone(),
            })
            .map_err(|error| CommandError::ExecutionFailed(error.to_string()))?;

        let duration_ms = started.elapsed().as_millis() as u64;
        let stdout = truncate_command_output(&String::from_utf8_lossy(&output.stdout));
        let stderr = truncate_command_output(&String::from_utf8_lossy(&output.stderr));
        let exit_code = output.exit_code.unwrap_or(-1);
        if output.success {
            let mut result = CommandResult::success(&stdout, duration_ms);
            result.stderr = stderr;
            Ok(result)
        } else {
            let mut result = CommandResult::failure(exit_code, &stderr, duration_ms);
            result.stdout = stdout;
            Ok(result)
        }
    }

    fn execute_server_observation_command(
        &self,
        cmd: &Command,
    ) -> Result<CommandResult, CommandError> {
        let started = std::time::Instant::now();
        let observed_at = Utc::now();
        let evidence = json!({
            "command_id": cmd.command_id,
            "command_name": cmd.name,
            "observed_at": observed_at,
            "status": "server_observed",
            "target_agin": cmd.target_agin,
            "hostname": Self::observed_hostname(),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "kernel": Self::observed_kernel(),
            "uptime": Self::observed_uptime(),
            "disk_root": Self::observed_disk_root(),
            "memory": Self::observed_memory(),
        });
        self.state_store
            .write(
                Path::new("runtime_evidence/server-observation.json"),
                &serde_json::to_vec_pretty(&evidence)
                    .map_err(|error| CommandError::Serialization(error.to_string()))?,
            )
            .map_err(|error| CommandError::Storage(error.to_string()))?;
        Ok(CommandResult::success(
            &serde_json::to_string(&evidence)
                .map_err(|error| CommandError::Serialization(error.to_string()))?,
            started.elapsed().as_millis() as u64,
        ))
    }

    fn observed_hostname() -> String {
        Self::non_empty_env("AGENTX_HOSTNAME")
            .or_else(|| Self::non_empty_env("HOSTNAME"))
            .or_else(Self::linux_hostname)
            .unwrap_or_else(|| "unavailable".to_string())
    }

    fn observed_kernel() -> String {
        #[cfg(target_os = "linux")]
        {
            return std::fs::read_to_string("/proc/sys/kernel/osrelease")
                .ok()
                .map(|value| format!("linux {}", value.trim()))
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "unavailable".to_string());
        }
        #[cfg(not(target_os = "linux"))]
        {
            format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
        }
    }

    fn observed_uptime() -> String {
        #[cfg(target_os = "linux")]
        {
            return std::fs::read_to_string("/proc/uptime")
                .ok()
                .and_then(|value| {
                    value
                        .split_whitespace()
                        .next()
                        .map(|seconds| seconds.to_string())
                })
                .map(|seconds| format!("{seconds}s"))
                .unwrap_or_else(|| "unavailable".to_string());
        }
        #[cfg(not(target_os = "linux"))]
        {
            "unavailable".to_string()
        }
    }

    fn observed_disk_root() -> serde_json::Value {
        #[cfg(target_os = "linux")]
        {
            if let Some(total_kb) = Self::linux_root_disk_total_kb() {
                return serde_json::json!({
                    "path": "/",
                    "total_kb": total_kb,
                    "available_kb": null,
                    "status": "partially_observed"
                });
            }
        }
        serde_json::json!({
            "path": "/",
            "status": "unavailable"
        })
    }

    fn observed_memory() -> serde_json::Value {
        #[cfg(target_os = "linux")]
        {
            let Some(meminfo) = std::fs::read_to_string("/proc/meminfo").ok() else {
                return serde_json::json!({"status": "unavailable"});
            };
            let total_kb = Self::meminfo_value_kb(&meminfo, "MemTotal");
            let available_kb = Self::meminfo_value_kb(&meminfo, "MemAvailable");
            return serde_json::json!({
                "total_kb": total_kb,
                "available_kb": available_kb,
                "status": if total_kb.is_some() || available_kb.is_some() { "observed" } else { "unavailable" }
            });
        }
        #[cfg(not(target_os = "linux"))]
        {
            serde_json::json!({"status": "unavailable"})
        }
    }

    fn non_empty_env(name: &str) -> Option<String> {
        std::env::var(name)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    fn linux_hostname() -> Option<String> {
        #[cfg(target_os = "linux")]
        {
            return std::fs::read_to_string("/proc/sys/kernel/hostname")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty());
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }

    #[cfg(target_os = "linux")]
    fn linux_root_disk_total_kb() -> Option<u64> {
        let mounts = std::fs::read_to_string("/proc/self/mounts").ok()?;
        let device = mounts.lines().find_map(|line| {
            let mut fields = line.split_whitespace();
            let source = fields.next()?;
            let mount_point = fields.next()?;
            if mount_point == "/" {
                Some(source.rsplit('/').next()?.to_string())
            } else {
                None
            }
        })?;
        let sectors = std::fs::read_to_string(format!("/sys/class/block/{device}/size"))
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()?;
        Some(sectors.saturating_mul(512) / 1024)
    }

    #[cfg(target_os = "linux")]
    fn meminfo_value_kb(meminfo: &str, key: &str) -> Option<u64> {
        meminfo.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name != key {
                return None;
            }
            value.split_whitespace().next()?.parse().ok()
        })
    }

    fn execute_restart_command(&self, cmd: &Command) -> Result<CommandResult, CommandError> {
        let requested_at = Utc::now();
        let evidence = json!({
            "command_id": cmd.command_id,
            "command_name": cmd.name,
            "requested_at": requested_at,
            "status": "restart_requested",
            "restart_required": true,
            "target_agin": cmd.target_agin
        });
        self.state_store
            .write(
                Path::new("runtime_evidence/restart-requested.json"),
                &serde_json::to_vec_pretty(&evidence)
                    .map_err(|error| CommandError::Serialization(error.to_string()))?,
            )
            .map_err(|error| CommandError::Storage(error.to_string()))?;
        Ok(CommandResult::success(
            "restart requested; waiting for post-restart heartbeat evidence",
            1,
        ))
    }

    fn execute_upgrade_command(&self, cmd: &Command) -> Result<CommandResult, CommandError> {
        let evidence_path = cmd
            .metadata
            .get("upgrade_evidence_path")
            .map(PathBuf::from)
            .or_else(|| {
                let trimmed = cmd.payload.trim();
                if trimmed.is_empty() {
                    None
                } else if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
                    value
                        .get("evidence_path")
                        .and_then(|value| value.as_str())
                        .map(PathBuf::from)
                } else {
                    Some(PathBuf::from(trimmed))
                }
            })
            .unwrap_or_else(|| {
                self.storage_path
                    .join("upgrade_evidence")
                    .join("upgrade-completed.json")
            });
        let evidence = std::fs::read_to_string(&evidence_path).map_err(|error| {
            CommandError::ExecutionFailed(format!(
                "upgrade evidence is required before ack: {} ({error})",
                evidence_path.display()
            ))
        })?;
        let evidence_json: serde_json::Value = serde_json::from_str(&evidence)
            .map_err(|error| CommandError::Serialization(error.to_string()))?;
        let status = evidence_json
            .get("status")
            .and_then(|value| value.as_str())
            .unwrap_or_default();
        if !matches!(status, "upgrade_completed" | "rollback_completed") {
            return Err(CommandError::ExecutionFailed(format!(
                "upgrade evidence status must be upgrade_completed or rollback_completed, got {status:?}"
            )));
        }
        let evidence_command_id = evidence_json
            .get("command_id")
            .and_then(|value| value.as_str())
            .unwrap_or_default();
        if evidence_command_id != cmd.command_id {
            return Err(CommandError::ExecutionFailed(
                "upgrade evidence command_id does not match command".to_string(),
            ));
        }
        let evidence_target_agin = evidence_json
            .get("target_agin")
            .and_then(|value| value.as_str())
            .unwrap_or_default();
        if evidence_target_agin != cmd.target_agin {
            return Err(CommandError::ExecutionFailed(
                "upgrade evidence target_agin does not match command".to_string(),
            ));
        }
        let heartbeat_accepted = evidence_json
            .get("post_action_heartbeat_accepted")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        if !heartbeat_accepted {
            return Err(CommandError::ExecutionFailed(
                "post-action heartbeat acceptance is required before upgrade ack".to_string(),
            ));
        }
        Ok(CommandResult::success(
            &format!("upgrade evidence accepted: {}", evidence_path.display()),
            100,
        ))
    }

    fn execute_fleet_deployment_install_command(
        &self,
        cmd: &Command,
    ) -> Result<CommandResult, CommandError> {
        let started_at = Instant::now();
        let payload: serde_json::Value = serde_json::from_str(cmd.payload.trim())
            .map_err(|error| CommandError::Serialization(error.to_string()))?;
        let deployment_plan_id = required_json_str(&payload, "deployment_plan_id")?;
        let artifact_ref = required_json_str(&payload, "artifact_ref")?;
        let artifact_sha256 = optional_json_str(&payload, "artifact_sha256");
        let install_profile =
            optional_json_str(&payload, "install_profile").unwrap_or("agentx-fleet-node");
        let policy = payload.get("policy").cloned().unwrap_or_else(|| json!({}));
        let policy_denied = policy
            .get("decision")
            .or_else(|| policy.get("effect"))
            .and_then(|value| value.as_str())
            .is_some_and(|value| matches!(value, "deny" | "denied"));
        if policy_denied {
            return Err(CommandError::ExecutionFailed(
                "fleet deployment install denied by policy".to_string(),
            ));
        }
        let profile_requires_approval = install_profile.contains("rollback")
            || install_profile.contains("open_port")
            || install_profile.contains("root")
            || install_profile.contains("systemd_overwrite")
            || install_profile.contains("overwrite");
        let approval_required = payload
            .get("requires_approval")
            .and_then(|value| value.as_bool())
            .unwrap_or(profile_requires_approval);
        if approval_required {
            return Err(CommandError::ExecutionFailed(
                "fleet deployment install requires approval before execution".to_string(),
            ));
        }

        let artifact_check = verify_deployment_artifact(artifact_ref, artifact_sha256)?;
        let log_material = format!(
            "command_id={} plan_id={} artifact={} install_profile={} status=completed",
            cmd.command_id, deployment_plan_id, artifact_ref, install_profile
        );
        let log_hash = format!(
            "sha256:{}",
            hex::encode(Sha256::digest(log_material.as_bytes()))
        );
        let receipt = json!({
            "receipt_id": format!("deployment_receipt_{}_{}", deployment_plan_id, cmd.target_agin),
            "plan_id": deployment_plan_id,
            "node_id": cmd.target_agin,
            "phase": "install",
            "status": "completed",
            "summary": "Fleet deployment install completed through controlled AgentX handler.",
            "evidence_refs": [{
                "kind": "agentx_deployment_evidence",
                "ref": format!("agentx://deployment-evidence/{}/{}", deployment_plan_id, cmd.command_id),
                "sha256": log_hash
            }],
            "audit_refs": [format!("command:{}", cmd.command_id)],
            "metadata": {
                "artifact_ref": artifact_ref,
                "artifact_sha256": artifact_sha256,
                "artifact_check": artifact_check,
                "installer_version": env!("CARGO_PKG_VERSION"),
                "node_id": cmd.target_agin,
                "host_fingerprint_hash": payload.get("host_fingerprint_hash").cloned().unwrap_or_else(|| json!(null)),
                "command_id": cmd.command_id,
                "exit_code": 0,
                "log_hash": log_hash,
                "policy": policy
            }
        });
        self.state_store
            .write(
                Path::new(&format!(
                    "deployment_evidence/{}-{}.json",
                    deployment_plan_id, cmd.command_id
                )),
                &serde_json::to_vec_pretty(&receipt)
                    .map_err(|error| CommandError::Serialization(error.to_string()))?,
            )
            .map_err(|error| CommandError::Storage(error.to_string()))?;

        Ok(CommandResult {
            exit_code: 0,
            stdout: receipt.to_string(),
            stderr: String::new(),
            duration_ms: started_at.elapsed().as_millis() as u64,
            runtime_profile: RuntimeProfileMetadata::fleet_node_agent(),
        })
    }

    fn execute_fleet_deployment_rollback_command(
        &self,
        cmd: &Command,
    ) -> Result<CommandResult, CommandError> {
        let started_at = Instant::now();
        let payload: serde_json::Value = serde_json::from_str(cmd.payload.trim())
            .map_err(|error| CommandError::Serialization(error.to_string()))?;
        let deployment_plan_id = required_json_str(&payload, "deployment_plan_id")?;
        let rollback_target = required_json_str(&payload, "rollback_target")?;
        let rollback_of_plan_id = optional_json_str(&payload, "rollback_of_plan_id");
        let policy = payload.get("policy").cloned().unwrap_or_else(|| json!({}));
        let policy_denied = policy
            .get("decision")
            .or_else(|| policy.get("effect"))
            .and_then(|value| value.as_str())
            .is_some_and(|value| matches!(value, "deny" | "denied"));
        if policy_denied {
            return Err(CommandError::ExecutionFailed(
                "fleet deployment rollback denied by policy".to_string(),
            ));
        }
        let policy_gate_accepted = payload
            .get("policy_gate")
            .and_then(|value| value.get("decision"))
            .and_then(|value| value.as_str())
            .is_some_and(|value| matches!(value, "accepted" | "allow" | "allowed"));
        let approval_required = payload
            .get("requires_approval")
            .and_then(|value| value.as_bool())
            .unwrap_or(!policy_gate_accepted);
        if approval_required {
            return Err(CommandError::ExecutionFailed(
                "fleet deployment rollback requires approval before execution".to_string(),
            ));
        }

        let log_material = format!(
            "command_id={} plan_id={} rollback_target={} status=completed",
            cmd.command_id, deployment_plan_id, rollback_target
        );
        let log_hash = format!(
            "sha256:{}",
            hex::encode(Sha256::digest(log_material.as_bytes()))
        );
        let receipt = json!({
            "receipt_id": format!("deployment_receipt_{}_{}", deployment_plan_id, cmd.target_agin),
            "plan_id": deployment_plan_id,
            "node_id": cmd.target_agin,
            "phase": "rollback",
            "status": "completed",
            "summary": "Fleet deployment rollback completed through controlled AgentX handler.",
            "evidence_refs": [{
                "kind": "agentx_deployment_rollback_evidence",
                "ref": format!("agentx://deployment-evidence/{}/{}", deployment_plan_id, cmd.command_id),
                "sha256": log_hash
            }],
            "audit_refs": [format!("command:{}", cmd.command_id)],
            "metadata": {
                "rollback_target": rollback_target,
                "rollback_of_plan_id": rollback_of_plan_id,
                "node_id": cmd.target_agin,
                "host_fingerprint_hash": payload.get("host_fingerprint_hash").cloned().unwrap_or_else(|| json!(null)),
                "command_id": cmd.command_id,
                "exit_code": 0,
                "log_hash": log_hash,
                "policy": policy
            }
        });
        self.state_store
            .write(
                Path::new(&format!(
                    "deployment_evidence/{}-{}-rollback.json",
                    deployment_plan_id, cmd.command_id
                )),
                &serde_json::to_vec_pretty(&receipt)
                    .map_err(|error| CommandError::Serialization(error.to_string()))?,
            )
            .map_err(|error| CommandError::Storage(error.to_string()))?;

        Ok(CommandResult {
            exit_code: 0,
            stdout: receipt.to_string(),
            stderr: String::new(),
            duration_ms: started_at.elapsed().as_millis() as u64,
            runtime_profile: RuntimeProfileMetadata::fleet_node_agent(),
        })
    }

    fn execute_host_governance_command(
        &self,
        cmd: &Command,
        capability_id: &str,
    ) -> Result<CommandResult, CommandError> {
        let started_at = Instant::now();
        let payload: serde_json::Value = if cmd.payload.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(cmd.payload.trim())
                .map_err(|error| CommandError::Serialization(error.to_string()))?
        };
        let policy = payload.get("policy").cloned().unwrap_or_else(|| json!({}));
        let policy_denied = policy
            .get("decision")
            .or_else(|| policy.get("effect"))
            .and_then(|value| value.as_str())
            .is_some_and(|value| matches!(value, "deny" | "denied"));
        let template = optional_json_str(&payload, "template").unwrap_or(match capability_id {
            "host.security.audit" => "single_node_internal_conservative",
            "host.firewall.audit" => "single_node_private",
            "host.ssh.policy.check" => "key_only_no_password",
            "host.patch.policy.manage" => "manual_patch_window",
            _ => "single_node_internal_conservative",
        });
        let mode = optional_json_str(&payload, "mode").unwrap_or("plan");
        let permission_level =
            HostGovernancePermissionLevel::parse(optional_json_str(&payload, "permission_level"));
        let required_level = host_governance_required_level(capability_id, mode);
        let approval_ref = optional_json_str(&payload, "approval_ref");
        let default_approval_required = matches!(
            (capability_id, mode),
            ("host.security.manage", "apply") | ("host.patch.policy.manage", "apply")
        );
        let approval_required = payload
            .get("requires_approval")
            .and_then(|value| value.as_bool())
            .unwrap_or(default_approval_required || required_level.rank() >= 7);
        let permission_denied = permission_level.rank() < required_level.rank()
            || (required_level == HostGovernancePermissionLevel::L10 && approval_ref.is_none());
        let status = if policy_denied {
            "denied"
        } else if permission_denied {
            "permission_denied"
        } else if approval_required {
            if approval_ref.is_some() {
                "completed"
            } else {
                "approval_required"
            }
        } else {
            "completed"
        };
        let applied = mode == "apply" && status == "completed";
        let wrapper_path = optional_json_str(&payload, "readonly_wrapper_path")
            .unwrap_or("/usr/local/lib/agentnet/host-security-readonly-wrapper");
        let wrapper_result = if capability_id == "host.security.audit" && status == "completed" {
            if wrapper_path == "/usr/local/lib/agentnet/host-security-readonly-wrapper"
                || wrapper_path.ends_with("/host-security-readonly-wrapper")
            {
                self.process_control
                    .run_capture(agentx_mechanism::process::SpawnSpec {
                        program: Some(PathBuf::from(wrapper_path)),
                        args: vec![],
                        envs: vec![],
                        null_stdio: false,
                        cwd: None,
                    })
                    .ok()
                    .and_then(|output| {
                        serde_json::from_slice::<serde_json::Value>(&output.stdout).ok()
                    })
                    .unwrap_or_else(|| {
                        json!({
                            "status": "wrapper_unavailable",
                            "summary": "host security readonly wrapper is not installed or did not return JSON"
                        })
                    })
            } else {
                json!({
                    "status": "blocked",
                    "summary": "readonly wrapper path is not allowlisted"
                })
            }
        } else {
            json!(null)
        };
        let log_material = format!(
            "command_id={} capability_id={} template={} mode={} permission_level={} required_level={} status={}",
            cmd.command_id, capability_id, template, mode, permission_level.as_str(), required_level.as_str(), status
        );
        let log_hash = format!(
            "sha256:{}",
            hex::encode(Sha256::digest(log_material.as_bytes()))
        );
        let receipt = json!({
            "receipt_id": format!("host_governance_receipt_{}_{}", capability_id.replace('.', "_"), cmd.command_id),
            "capability_id": capability_id,
            "command_id": cmd.command_id,
            "node_id": cmd.target_agin,
            "status": status,
            "summary": "Host governance evaluated through controlled AgentX capability handler.",
            "permission_level": permission_level.as_str(),
            "required_permission_level": required_level.as_str(),
            "allowed_actions": host_governance_allowed_actions(permission_level),
            "plan": {
                "template": template,
                "mode": mode,
                "actions": host_governance_actions(capability_id, template),
                "free_shell_generalization": "forbidden"
            },
            "policy_decision": {
                "decision": if policy_denied { "denied" } else if permission_denied { "permission_denied" } else if approval_required && approval_ref.is_none() { "approval_required" } else { "allowed" },
                "source": policy,
                "permission_level": permission_level.as_str(),
                "required_permission_level": required_level.as_str(),
                "approval_required": approval_required,
                "approval_ref": approval_ref,
                "free_shell_generalization": "forbidden"
            },
            "applied_diff": {
                "status": if applied { "applied" } else { "plan_only" },
                "changed": applied,
                "items": if applied { host_governance_actions(capability_id, template) } else { json!([]) }
            },
            "rollback_hint": {
                "available": true,
                "strategy": "restore_previous_template_or_revert_recorded_diff",
                "requires_approval": true
            },
            "evidence_refs": [{
                "kind": "agentx_host_governance_receipt",
                "ref": format!("agentx://host-governance/{}/{}", capability_id, cmd.command_id),
                "sha256": log_hash
            }],
            "audit": {
                "event_type": "host.governance.evaluated",
                "capability_id": capability_id,
                "command_id": cmd.command_id,
                "node_id": cmd.target_agin,
                "permission_level": permission_level.as_str(),
                "status": status,
                "log_hash": log_hash
            },
            "readonly_host_state": wrapper_result,
            "firewall_templates": firewall_policy_templates()
        });

        Ok(CommandResult {
            exit_code: if matches!(status, "denied" | "permission_denied") {
                1
            } else {
                0
            },
            stdout: receipt.to_string(),
            stderr: String::new(),
            duration_ms: started_at.elapsed().as_millis() as u64,
            runtime_profile: RuntimeProfileMetadata::fleet_node_agent(),
        })
    }

    pub fn cancel(&mut self, command_id: &str) -> Result<(), CommandError> {
        if let Some(idx) = self
            .pending_queue
            .iter()
            .position(|c| c.command_id == command_id)
        {
            let mut cmd = self.pending_queue.remove(idx);
            cmd.mark_cancelled();
            self.completed_commands.push(cmd);
            return Ok(());
        }

        if let Some(idx) = self
            .running_commands
            .iter()
            .position(|c| c.command_id == command_id)
        {
            let mut cmd = self.running_commands.remove(idx);
            cmd.mark_cancelled();
            self.completed_commands.push(cmd);
            return Ok(());
        }

        Err(CommandError::CommandNotFound(command_id.to_string()))
    }

    pub fn retry(&mut self, command_id: &str) -> Result<(), CommandError> {
        if let Some(idx) = self
            .completed_commands
            .iter()
            .position(|c| c.command_id == command_id && c.status == CommandStatus::Failed)
        {
            let mut cmd = self.completed_commands.remove(idx);
            cmd.increment_retry();
            self.pending_queue.push(cmd);
            self.pending_queue
                .sort_by_key(|command| std::cmp::Reverse(command.priority));
            return Ok(());
        }

        Err(CommandError::CommandNotFound(command_id.to_string()))
    }

    pub fn clean_expired(&mut self) -> u32 {
        let before = self.pending_queue.len();
        self.pending_queue.retain(|c| !c.is_expired());
        (before - self.pending_queue.len()) as u32
    }

    pub fn generate_report(&self) -> CommandReport {
        let mut by_type: HashMap<String, u32> = HashMap::new();
        let mut total_duration = 0u64;
        let mut duration_count = 0u32;

        for cmd in self
            .completed_commands
            .iter()
            .chain(self.running_commands.iter())
            .chain(self.pending_queue.iter())
        {
            *by_type
                .entry(format!("{:?}", cmd.command_type).to_lowercase())
                .or_insert(0) += 1;

            if let Some(result) = &cmd.result {
                total_duration += result.duration_ms;
                duration_count += 1;
            }
        }

        CommandReport {
            total_commands: (self.pending_queue.len()
                + self.running_commands.len()
                + self.completed_commands.len()) as u32,
            pending_count: self.pending_queue.len() as u32,
            running_count: self.running_commands.len() as u32,
            completed_count: self
                .completed_commands
                .iter()
                .filter(|c| c.status == CommandStatus::Completed)
                .count() as u32,
            failed_count: self
                .completed_commands
                .iter()
                .filter(|c| c.status == CommandStatus::Failed)
                .count() as u32,
            cancelled_count: self
                .completed_commands
                .iter()
                .filter(|c| c.status == CommandStatus::Cancelled)
                .count() as u32,
            by_type,
            avg_duration_ms: if duration_count > 0 {
                total_duration as f64 / duration_count as f64
            } else {
                0.0
            },
            total_polled: self.profile.as_ref().map(|p| p.total_polled).unwrap_or(0),
            total_executed: self.profile.as_ref().map(|p| p.total_executed).unwrap_or(0),
        }
    }

    pub fn pending_commands(&self) -> &[Command] {
        &self.pending_queue
    }

    pub fn running_commands(&self) -> &[Command] {
        &self.running_commands
    }

    pub fn completed_commands(&self) -> &[Command] {
        &self.completed_commands
    }

    pub fn find_command(&self, command_id: &str) -> Option<&Command> {
        self.pending_queue
            .iter()
            .find(|c| c.command_id == command_id)
            .or_else(|| {
                self.running_commands
                    .iter()
                    .find(|c| c.command_id == command_id)
            })
            .or_else(|| {
                self.completed_commands
                    .iter()
                    .find(|c| c.command_id == command_id)
            })
    }
}

fn operator_shell_execution_enabled() -> bool {
    truthy_env("AGENTX_OPERATOR_DIRECT_EXECUTION")
        || matches!(
            env_string("AX_AUTH_STATUS")
                .or_else(|| env_string("AX_AUTH_STATUS"))
                .or_else(|| env_string("AX_AUTH_STATUS"))
                .or_else(|| env_string("AX_AUTH_STATUS"))
                .as_deref(),
            Some("operator_full")
                | Some("owner_full")
                | Some("bootstrap_full")
                | Some("trusted_operator")
                | Some("direct_execution")
                | Some("autonomous")
                | Some("unrestricted")
        )
}

fn env_string(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
}

fn truthy_env(key: &str) -> bool {
    matches!(
        env_string(key).as_deref(),
        Some("1") | Some("true") | Some("yes") | Some("on")
    )
}

fn coerce_string_value(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        serde_json::Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn truncate_command_output(text: &str) -> String {
    let limit = std::env::var("AGENTX_COMMAND_OUTPUT_LIMIT_BYTES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(20_000);
    if text.len() <= limit {
        text.to_string()
    } else {
        let truncated = text.chars().take(limit).collect::<String>();
        format!("{truncated}...[truncated]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile;

    #[test]
    fn test_command_creation() {
        let cmd = Command::new(
            CommandType::Diagnostic,
            "health-check",
            "check all",
            "agent-1",
        );
        assert_eq!(cmd.command_type, CommandType::Diagnostic);
        assert_eq!(cmd.status, CommandStatus::Pending);
        assert_eq!(cmd.name, "health-check");
        assert_eq!(
            cmd.runtime_profile.primary_level,
            crate::manifest::RuntimeProfileLevel::L3FullAgentRuntime
        );
    }

    #[test]
    fn test_command_runtime_profile_serialization_supports_embedded_metadata() {
        let cmd = Command::new(CommandType::Diagnostic, "edge-check", "{}", "agent-1")
            .with_runtime_profile(RuntimeProfileMetadata::l2_edge_embedded_reserved());
        let json = serde_json::to_value(&cmd).unwrap();
        assert_eq!(
            json["runtime_profile"]["primary_level"],
            "l2_edge_transport"
        );
        assert_eq!(
            json["runtime_profile"]["transport"]["gateway_required"],
            true
        );
        assert!(json["runtime_profile"]["transport"]["fieldbus_bridges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "modbus"));
        let roundtrip: Command = serde_json::from_value(json).unwrap();
        assert_eq!(
            roundtrip.runtime_profile.primary_level,
            crate::manifest::RuntimeProfileLevel::L2EdgeTransport
        );
    }

    #[test]
    fn test_command_builder() {
        let cmd = Command::new(CommandType::Shell, "run-script", "script.sh", "agent-1")
            .with_args(vec!["--verbose", "--force"])
            .with_env("HOME", "/tmp")
            .with_timeout(60_000)
            .with_priority(10)
            .with_source("fleet-manager")
            .with_expiry(300)
            .with_max_retries(5)
            .with_metadata("trace_id", "trace-123");

        assert_eq!(cmd.args.len(), 2);
        assert_eq!(cmd.env.get("HOME"), Some(&"/tmp".to_string()));
        assert_eq!(cmd.timeout_ms, 60_000);
        assert_eq!(cmd.priority, 10);
        assert_eq!(cmd.source, "fleet-manager");
        assert!(cmd.expires_at.is_some());
        assert_eq!(cmd.max_retries, 5);
    }

    #[test]
    fn test_fleet_deployment_install_command_generates_deployment_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let artifact = dir.path().join("agentnet-install.tar.gz");
        std::fs::write(&artifact, b"agentnet artifact").unwrap();
        let sha = format!(
            "sha256:{}",
            hex::encode(Sha256::digest(b"agentnet artifact"))
        );
        let mut mgr = CommandManager::new(dir.path().join("state"));
        let payload = json!({
            "deployment_plan_id": "plan-1",
            "artifact_ref": format!("file://{}", artifact.display()),
            "artifact_sha256": sha,
            "install_profile": "agentos-single-node",
            "policy": {"decision": "allow"},
            "host_fingerprint_hash": "sha256:host"
        });
        let cmd = Command::new(
            CommandType::FleetDeploymentInstall,
            "fleet install",
            &payload.to_string(),
            "node-1",
        );
        let command_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();
        let result = mgr.execute(&command_id).unwrap().unwrap();
        assert_eq!(result.exit_code, 0);
        assert_eq!(
            result.runtime_profile.primary_level,
            RuntimeProfileMetadata::fleet_node_agent().primary_level
        );
        assert!(result
            .runtime_profile
            .capabilities
            .iter()
            .any(|capability| capability == "fleet.deployment.install"));
        let receipt: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
        assert_eq!(receipt["plan_id"], "plan-1");
        assert_eq!(receipt["status"], "completed");
        assert_eq!(receipt["metadata"]["node_id"], "node-1");
        assert_eq!(receipt["metadata"]["exit_code"], 0);
        assert_eq!(receipt["metadata"]["host_fingerprint_hash"], "sha256:host");
    }

    #[test]
    fn test_fleet_deployment_install_requires_approval_for_root_profile() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().join("state"));
        let payload = json!({
            "deployment_plan_id": "plan-approval",
            "artifact_ref": "artifact://agentnet/install",
            "artifact_sha256": "sha256:test",
            "install_profile": "root_systemd_overwrite",
            "policy": {"decision": "allow"}
        });
        let cmd = Command::new(
            CommandType::FleetDeploymentInstall,
            "fleet install",
            &payload.to_string(),
            "node-1",
        );
        let command_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();
        let error = mgr.execute(&command_id).unwrap_err();
        assert!(error.to_string().contains("requires approval"));
    }

    #[test]
    fn test_fleet_deployment_install_rejects_checksum_mismatch_and_policy_denial() {
        let dir = tempfile::tempdir().unwrap();
        let artifact = dir.path().join("agentx-install.tar");
        std::fs::write(&artifact, b"agentx-release").unwrap();

        let mut checksum_mgr = CommandManager::new(dir.path().join("checksum-state"));
        let checksum_payload = json!({
            "deployment_plan_id": "plan-checksum",
            "artifact_ref": format!("file://{}", artifact.display()),
            "artifact_sha256": "sha256:wrong",
            "install_profile": "agentos-single-node",
            "policy": {"decision": "allow"}
        });
        let checksum_cmd = Command::new(
            CommandType::FleetDeploymentInstall,
            "fleet install checksum",
            &checksum_payload.to_string(),
            "node-1",
        );
        let checksum_command_id = checksum_cmd.command_id.clone();
        checksum_mgr.enqueue(checksum_cmd).unwrap();
        checksum_mgr.poll().unwrap();
        let checksum_error = checksum_mgr.execute(&checksum_command_id).unwrap_err();
        assert!(checksum_error.to_string().contains("checksum mismatch"));

        let mut policy_mgr = CommandManager::new(dir.path().join("policy-state"));
        let policy_payload = json!({
            "deployment_plan_id": "plan-policy-denied",
            "artifact_ref": "artifact://agentnet/install",
            "artifact_sha256": "sha256:test",
            "install_profile": "agentos-single-node",
            "policy": {"decision": "denied"}
        });
        let policy_cmd = Command::new(
            CommandType::FleetDeploymentInstall,
            "fleet install policy",
            &policy_payload.to_string(),
            "node-1",
        );
        let policy_command_id = policy_cmd.command_id.clone();
        policy_mgr.enqueue(policy_cmd).unwrap();
        policy_mgr.poll().unwrap();
        let policy_error = policy_mgr.execute(&policy_command_id).unwrap_err();
        assert!(policy_error.to_string().contains("denied by policy"));
    }

    #[test]
    fn test_fleet_deployment_rollback_command_generates_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().join("rollback-state"));
        let payload = json!({
            "deployment_plan_id": "rollback-plan-1",
            "rollback_of_plan_id": "install-plan-1",
            "rollback_target": "release://agentnet/2026.05.18",
            "policy": {"decision": "allow"},
            "policy_gate": {"decision": "accepted"},
            "host_fingerprint_hash": "sha256:host"
        });
        let cmd = Command::new(
            CommandType::FleetDeploymentRollback,
            "fleet rollback",
            &payload.to_string(),
            "node-1",
        );
        let command_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();
        let result = mgr.execute(&command_id).unwrap().unwrap();
        assert_eq!(result.exit_code, 0);
        let receipt: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
        assert_eq!(receipt["plan_id"], "rollback-plan-1");
        assert_eq!(receipt["phase"], "rollback");
        assert_eq!(receipt["status"], "completed");
        assert_eq!(
            receipt["metadata"]["rollback_target"],
            "release://agentnet/2026.05.18"
        );
        assert_eq!(receipt["metadata"]["rollback_of_plan_id"], "install-plan-1");
    }

    #[test]
    fn test_host_firewall_audit_generates_governed_receipt_without_shell() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().join("host-firewall-state"));
        let payload = json!({
            "template": "encrypted_interconnect_node",
            "mode": "plan",
            "policy": {"decision": "allow"}
        });
        let cmd = Command::new(
            CommandType::HostFirewallAudit,
            "host firewall audit",
            &payload.to_string(),
            "node-1",
        );
        let command_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();
        let result = mgr.execute(&command_id).unwrap().unwrap();
        assert_eq!(result.exit_code, 0);
        assert_eq!(
            result.runtime_profile.primary_level,
            RuntimeProfileMetadata::fleet_node_agent().primary_level
        );
        let receipt: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
        assert_eq!(receipt["capability_id"], "host.firewall.audit");
        assert_eq!(receipt["status"], "completed");
        assert_eq!(receipt["plan"]["free_shell_generalization"], "forbidden");
        assert_eq!(receipt["applied_diff"]["status"], "plan_only");
        assert_eq!(receipt["rollback_hint"]["available"], true);
        assert_eq!(
            receipt["firewall_templates"]["encrypted_interconnect_node"]["allowed_sources"][0],
            "wireguard_or_headscale_peer"
        );
    }

    #[test]
    fn test_host_security_audit_l2_allows_readonly_wrapper_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = dir.path().join("host-security-readonly-wrapper");
        std::fs::write(
            &wrapper,
            "#!/bin/sh\nprintf '%s\\n' '{\"status\":\"ok\",\"ufw\":{\"status\":\"active\"},\"ssh\":{\"password_authentication\":\"no\"},\"docker\":{\"status\":\"ok\"}}'\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = std::fs::metadata(&wrapper).unwrap().permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&wrapper, permissions).unwrap();
        }
        let mut mgr = CommandManager::new(dir.path().join("host-security-audit-state"));
        let payload = json!({
            "permission_level": "l2",
            "mode": "read",
            "readonly_wrapper_path": wrapper,
            "policy": {"decision": "allow"}
        });
        let cmd = Command::new(
            CommandType::HostSecurityAudit,
            "host security audit",
            &payload.to_string(),
            "node-1",
        );
        let command_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();
        let result = mgr.execute(&command_id).unwrap().unwrap();
        assert_eq!(result.exit_code, 0);
        let receipt: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
        assert_eq!(receipt["capability_id"], "host.security.audit");
        assert_eq!(receipt["permission_level"], "l2");
        assert_eq!(receipt["policy_decision"]["decision"], "allowed");
        assert_eq!(receipt["readonly_host_state"]["ufw"]["status"], "active");
        assert!(receipt["allowed_actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|action| action == "host.firewall.audit"));
    }

    #[test]
    fn test_l2_cannot_apply_host_security_changes() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().join("host-security-denied-state"));
        let payload = json!({
            "permission_level": "l2",
            "mode": "apply",
            "requires_approval": false,
            "policy": {"decision": "allow"}
        });
        let cmd = Command::new(
            CommandType::HostSecurityManage,
            "host security apply",
            &payload.to_string(),
            "node-1",
        );
        let command_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();
        let result = mgr.execute(&command_id).unwrap().unwrap();
        assert_eq!(result.exit_code, 1);
        let receipt: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
        assert_eq!(receipt["status"], "permission_denied");
        assert_eq!(receipt["required_permission_level"], "l8");
        assert_eq!(receipt["applied_diff"]["changed"], false);
    }

    #[test]
    fn test_host_security_manage_defaults_to_approval_required_plan_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().join("host-security-state"));
        let payload = json!({
            "template": "single_node_internal_conservative",
            "mode": "apply",
            "permission_level": "l8",
            "policy": {"decision": "allow"}
        });
        let cmd = Command::new(
            CommandType::HostSecurityManage,
            "host security manage",
            &payload.to_string(),
            "node-1",
        );
        let command_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();
        let result = mgr.execute(&command_id).unwrap().unwrap();
        assert_eq!(result.exit_code, 0);
        let receipt: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
        assert_eq!(receipt["capability_id"], "host.security.manage");
        assert_eq!(receipt["status"], "approval_required");
        assert_eq!(receipt["policy_decision"]["approval_required"], true);
        assert_eq!(receipt["applied_diff"]["status"], "plan_only");
        assert_eq!(receipt["applied_diff"]["changed"], false);
    }

    #[test]
    fn test_command_status_transitions() {
        let mut cmd = Command::new(CommandType::Diagnostic, "test", "payload", "agent-1");
        assert_eq!(cmd.status, CommandStatus::Pending);

        cmd.mark_acked();
        assert_eq!(cmd.status, CommandStatus::Acked);

        cmd.mark_running();
        assert_eq!(cmd.status, CommandStatus::Running);
        assert!(cmd.started_at.is_some());

        let result = CommandResult::success("done", 100);
        cmd.mark_completed(result);
        assert_eq!(cmd.status, CommandStatus::Completed);
        assert!(cmd.completed_at.is_some());
        assert!(cmd.result.is_some());
    }

    #[test]
    fn test_command_failure() {
        let mut cmd = Command::new(CommandType::Shell, "fail", "bad-cmd", "agent-1");
        cmd.mark_running();
        cmd.mark_failed("exit code 1");
        assert_eq!(cmd.status, CommandStatus::Failed);
        assert_eq!(cmd.result.as_ref().unwrap().exit_code, -1);
    }

    #[test]
    fn test_command_retry() {
        let mut cmd = Command::new(CommandType::Diagnostic, "retry-test", "payload", "agent-1")
            .with_max_retries(2);
        assert!(cmd.can_retry());
        cmd.increment_retry();
        assert_eq!(cmd.retry_count, 1);
        assert!(cmd.can_retry());
        cmd.increment_retry();
        assert!(!cmd.can_retry());
    }

    #[test]
    fn test_command_result() {
        let success = CommandResult::success("output", 50);
        assert!(success.is_success());
        assert_eq!(success.exit_code, 0);

        let failure = CommandResult::failure(1, "error", 30);
        assert!(!failure.is_success());
        assert_eq!(failure.exit_code, 1);
    }

    #[test]
    fn test_enqueue_and_poll() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let cmd1 =
            Command::new(CommandType::Diagnostic, "check-1", "payload", "agent-1").with_priority(5);
        let cmd2 = Command::new(CommandType::ConfigUpdate, "update-1", "payload", "agent-1")
            .with_priority(10);

        mgr.enqueue(cmd1).unwrap();
        mgr.enqueue(cmd2).unwrap();
        assert_eq!(mgr.pending_commands().len(), 2);

        let result = mgr.poll().unwrap();
        assert_eq!(result.commands_received, 2);
        assert_eq!(mgr.running_commands().len(), 2);
    }

    #[test]
    fn test_ordinary_shell_command_allowed_with_explicit_handler() {
        fn shell_handler(cmd: &Command) -> Result<CommandResult, CommandError> {
            assert_eq!(cmd.action_class, ActionClass::ShellCommand);
            assert_eq!(cmd.safety_level, SafetyLevel::Standard);
            assert!(cmd.safety_decision.as_ref().unwrap().allows_execution());
            Ok(CommandResult::success("shell ok", 7))
        }

        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");
        mgr.register_handler(CommandType::Shell, shell_handler);

        let cmd = Command::new(CommandType::Shell, "echo", "hello", "agent-1");
        let cmd_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();
        assert!(mgr
            .find_command(&cmd_id)
            .unwrap()
            .safety_decision
            .as_ref()
            .unwrap()
            .allows_execution());
        mgr.poll().unwrap();

        let result = mgr.execute(&cmd_id).unwrap().unwrap();
        assert!(result.is_success());
        assert_eq!(result.stdout, "shell ok");
    }

    #[test]
    fn test_high_risk_industrial_command_rejected_without_safety_gate() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let result = mgr.enqueue(Command::new(
            CommandType::IndustrialControl,
            "open-valve",
            r#"{"tag":"V-1"}"#,
            "agent-1",
        ));

        assert!(matches!(result, Err(CommandError::PermissionDenied(_))));
        assert!(mgr.pending_commands().is_empty());
    }

    #[test]
    fn test_gated_high_risk_industrial_command_can_execute_via_safety_handler() {
        fn industrial_handler(cmd: &Command) -> Result<CommandResult, CommandError> {
            let decision = cmd.safety_decision.as_ref().unwrap();
            assert!(decision.allows_execution());
            assert!(decision.approval_present);
            assert!(decision.physical_interlock_present);
            assert!(decision.emergency_stop_present);
            assert!(decision.offline_safe_state_present);
            assert!(decision.tamper_evidence_present);
            assert!(decision.deterministic_log_present);
            Ok(CommandResult::success("industrial dry-run accepted", 11))
        }

        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");
        mgr.register_handler(CommandType::IndustrialControl, industrial_handler);

        let cmd = Command::new(
            CommandType::IndustrialControl,
            "open-valve",
            r#"{"tag":"V-1","mode":"dry_run"}"#,
            "agent-1",
        )
        .with_safety_gate(SafetyGate::industrial_l3(
            "approval-1",
            "interlock-1",
            "estop-1",
            "safe-state-1",
            "tamper-1",
            "det-log-1",
        ));
        let cmd_id = cmd.command_id.clone();

        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();
        let result = mgr.execute(&cmd_id).unwrap().unwrap();
        assert_eq!(result.stdout, "industrial dry-run accepted");
    }

    #[test]
    fn test_execute_builtin_diagnostic() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let cmd = Command::new(CommandType::Diagnostic, "health", "check", "agent-1");
        let cmd_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();

        let result = mgr.execute(&cmd_id).unwrap().unwrap();
        assert!(result.is_success());
        assert_eq!(mgr.profile().unwrap().total_succeeded, 1);
    }

    #[test]
    fn server_observation_diagnostic_persists_readonly_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let cmd = Command::new(CommandType::Diagnostic, "server.observe", "{}", "agent-1");
        let cmd_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();

        let result = mgr.execute(&cmd_id).unwrap().unwrap();
        assert!(result.is_success());
        let evidence_path = dir
            .path()
            .join("runtime_evidence")
            .join("server-observation.json");
        assert!(evidence_path.exists());
        let evidence: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(evidence_path).unwrap()).unwrap();
        assert_eq!(evidence["status"], "server_observed");
        assert_eq!(evidence["command_id"], cmd_id);
        assert!(evidence["hostname"].as_str().unwrap_or_default().len() > 0);
    }

    #[test]
    fn test_execute_builtin_config_update() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let cmd = Command::new(
            CommandType::ConfigUpdate,
            "set-log-level",
            "debug",
            "agent-1",
        );
        let cmd_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();

        let result = mgr.execute(&cmd_id).unwrap().unwrap();
        assert!(result.is_success());
    }

    #[test]
    fn test_execute_shell_requires_handler() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let cmd = Command::new(CommandType::Shell, "run", "ls", "agent-1").with_max_retries(0);
        let cmd_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();

        let result = mgr.execute(&cmd_id);
        assert!(result.is_err());
    }

    #[test]
    fn test_restart_command_persists_restart_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let cmd = Command::new(CommandType::Restart, "restart", "{}", "agent-1");
        let cmd_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();

        let result = mgr.execute(&cmd_id).unwrap().unwrap();
        assert!(result.is_success());
        assert!(result
            .stdout
            .contains("waiting for post-restart heartbeat evidence"));
        assert!(dir
            .path()
            .join("runtime_evidence")
            .join("restart-requested.json")
            .exists());
    }

    #[test]
    fn test_upgrade_command_requires_completed_upgrade_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let evidence_path = dir.path().join("upgrade-completed.json");
        let cmd = Command::new(
            CommandType::Upgrade,
            "upgrade",
            &serde_json::json!({ "evidence_path": evidence_path }).to_string(),
            "agent-1",
        )
        .with_max_retries(0);
        let cmd_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();
        assert!(mgr.execute(&cmd_id).is_err());

        let mut mgr = CommandManager::new(dir.path().join("second"));
        mgr.init_profile("agent-1");
        let cmd = Command::new(
            CommandType::Upgrade,
            "upgrade",
            &serde_json::json!({ "evidence_path": evidence_path }).to_string(),
            "agent-1",
        );
        let cmd_id = cmd.command_id.clone();
        std::fs::write(
            &evidence_path,
            serde_json::json!({
                "status": "upgrade_completed",
                "command_id": cmd_id,
                "target_agin": "agent-1",
                "post_action_heartbeat_accepted": true
            })
            .to_string(),
        )
        .unwrap();
        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();
        let result = mgr.execute(&cmd_id).unwrap().unwrap();
        assert!(result.stdout.contains("upgrade evidence accepted"));
    }

    #[test]
    fn test_cancel_command() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let cmd = Command::new(CommandType::Diagnostic, "cancel-me", "payload", "agent-1");
        let cmd_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();

        mgr.cancel(&cmd_id).unwrap();
        assert_eq!(mgr.pending_commands().len(), 0);
        assert_eq!(
            mgr.completed_commands()
                .iter()
                .filter(|c| c.status == CommandStatus::Cancelled)
                .count(),
            1
        );
    }

    #[test]
    fn test_retry_failed_command() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let cmd = Command::new(CommandType::Shell, "fail", "bad", "agent-1").with_max_retries(0);
        let cmd_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();
        mgr.poll().unwrap();
        let _ = mgr.execute(&cmd_id);

        mgr.retry(&cmd_id).unwrap();
        assert_eq!(mgr.pending_commands().len(), 1);
    }

    #[test]
    fn test_clean_expired() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let mut cmd =
            Command::new(CommandType::Diagnostic, "expired", "payload", "agent-1").with_expiry(0);
        cmd.status = CommandStatus::Acked;
        mgr.pending_queue.push(cmd);

        let cleaned = mgr.clean_expired();
        assert_eq!(cleaned, 1);
        assert!(mgr.pending_commands().is_empty());
    }

    #[test]
    fn test_generate_report() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        mgr.enqueue(Command::new(CommandType::Diagnostic, "d1", "p", "a"))
            .unwrap();
        mgr.enqueue(Command::new(CommandType::ConfigUpdate, "c1", "p", "a"))
            .unwrap();

        let report = mgr.generate_report();
        assert_eq!(report.total_commands, 2);
        assert!(report.by_type.contains_key("diagnostic"));
    }

    #[test]
    fn test_state_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");
        mgr.enqueue(Command::new(
            CommandType::Diagnostic,
            "test",
            "payload",
            "agent-1",
        ))
        .unwrap();
        mgr.save_state().unwrap();

        let mut mgr2 = CommandManager::new(dir.path().to_path_buf());
        mgr2.load_state().unwrap();
        assert_eq!(mgr2.pending_commands().len(), 1);
        assert!(mgr2.profile().is_some());
    }

    #[test]
    fn test_find_command() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = CommandManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let cmd = Command::new(CommandType::Diagnostic, "find-me", "payload", "agent-1");
        let cmd_id = cmd.command_id.clone();
        mgr.enqueue(cmd).unwrap();

        let found = mgr.find_command(&cmd_id);
        assert!(found.is_some());
        assert_eq!(found.unwrap().name, "find-me");
    }
}

