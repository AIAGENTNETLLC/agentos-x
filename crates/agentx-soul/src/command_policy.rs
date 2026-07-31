//! Agent 命令策略契约（纯策略层·WP-8 Slice 1 从 product/command.rs 迁入）。
//! 命令类型/状态/安全门(SafetyGate/SafetyDecision)/动作分类/主机治理权限/Command 本体。
//! **不碰 process/reqwest/fs**（依赖铁律）；执行器 CommandManager 留 product 聚合层。

use crate::lifecycle::RuntimeProfileMetadata;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use thiserror::Error;
use utoipa::ToSchema;

#[derive(Debug, Error)]
pub enum CommandError {
    #[error("storage error: {0}")]
    Storage(String),
    #[error("command not found: {0}")]
    CommandNotFound(String),
    #[error("execution failed: {0}")]
    ExecutionFailed(String),
    #[error("command expired: {0}")]
    CommandExpired(String),
    #[error("command already completed: {0}")]
    AlreadyCompleted(String),
    #[error("serialization error: {0}")]
    Serialization(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("unsupported command: {0}")]
    Unsupported(String),
    #[error("timeout: {0}")]
    Timeout(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CommandStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Cancelled,
    Expired,
    Acked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CommandType {
    Shell,
    ConfigUpdate,
    AgentXLlmConfigure,
    AgentXLlmComplete,
    FleetDeploymentInstall,
    FleetDeploymentRollback,
    HostSecurityAudit,
    HostSecurityManage,
    HostFirewallAudit,
    HostSshPolicyCheck,
    HostPatchPolicyManage,
    Upgrade,
    Restart,
    Diagnostic,
    IndustrialControl,
    PhysicalControl,
    Custom,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ActionClass {
    #[default]
    ShellCommand,
    LocalRuntime,
    IndustrialControl,
    PhysicalControl,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SafetyLevel {
    #[default]
    Standard,
    Guarded,
    HighRisk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum HostGovernancePermissionLevel {
    L1,
    L2,
    L3,
    L4,
    L5,
    L6,
    L7,
    L8,
    L9,
    L10,
}

impl Default for HostGovernancePermissionLevel {
    /// Agent-first 出厂默认：主机治理顶级 L10。
    fn default() -> Self {
        Self::L10
    }
}

impl HostGovernancePermissionLevel {
    pub fn parse(value: Option<&str>) -> Self {
        match value.unwrap_or("l10").trim().to_ascii_lowercase().as_str() {
            "l1" | "1" => Self::L1,
            "l2" | "2" => Self::L2,
            "l3" | "3" => Self::L3,
            "l4" | "4" => Self::L4,
            "l5" | "5" => Self::L5,
            "l6" | "6" => Self::L6,
            "l7" | "7" => Self::L7,
            "l8" | "8" => Self::L8,
            "l9" | "9" => Self::L9,
            "l10" | "10" => Self::L10,
            // 未知/空 → 出厂 L10（agent-first），禁止静默掉回 L2
            _ => Self::L10,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::L1 => "l1",
            Self::L2 => "l2",
            Self::L3 => "l3",
            Self::L4 => "l4",
            Self::L5 => "l5",
            Self::L6 => "l6",
            Self::L7 => "l7",
            Self::L8 => "l8",
            Self::L9 => "l9",
            Self::L10 => "l10",
        }
    }

    pub fn rank(self) -> u8 {
        match self {
            Self::L1 => 1,
            Self::L2 => 2,
            Self::L3 => 3,
            Self::L4 => 4,
            Self::L5 => 5,
            Self::L6 => 6,
            Self::L7 => 7,
            Self::L8 => 8,
            Self::L9 => 9,
            Self::L10 => 10,
        }
    }
}

pub fn host_governance_allowed_actions(level: HostGovernancePermissionLevel) -> Vec<&'static str> {
    let mut actions = vec!["host.health.read"];
    if level.rank() >= 2 {
        actions.extend([
            "host.security.audit",
            "host.firewall.audit",
            "host.ssh.policy.check",
        ]);
    }
    if level.rank() >= 3 {
        actions.push("host.audit.evidence.create");
    }
    if level.rank() >= 4 {
        actions.push("host.security.plan");
    }
    if level.rank() >= 5 {
        actions.push("host.agentnet.low_risk.repair");
    }
    if level.rank() >= 6 {
        actions.push("host.service.manage");
    }
    if level.rank() >= 7 {
        actions.push("host.firewall.manage");
    }
    if level.rank() >= 8 {
        actions.extend(["host.ssh.policy.manage", "host.patch.policy.manage"]);
    }
    if level.rank() >= 9 {
        actions.push("host.recovery.rollback");
    }
    if level.rank() >= 10 {
        actions.push("host.root.admin");
    }
    actions
}

pub fn host_governance_required_level(
    capability_id: &str,
    mode: &str,
) -> HostGovernancePermissionLevel {
    match (capability_id, mode) {
        ("host.security.audit", _) | ("host.firewall.audit", _) | ("host.ssh.policy.check", _) => {
            HostGovernancePermissionLevel::L2
        }
        ("host.patch.policy.manage", "apply") => HostGovernancePermissionLevel::L8,
        ("host.security.manage", "apply") => HostGovernancePermissionLevel::L8,
        ("host.security.manage", _) | ("host.patch.policy.manage", _) => {
            HostGovernancePermissionLevel::L4
        }
        _ => HostGovernancePermissionLevel::L4,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SafetyDecisionStatus {
    Allowed,
    Rejected,
    Unsupported,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SafetyGate {
    pub approval_id: Option<String>,
    pub physical_interlock_id: Option<String>,
    pub emergency_stop_id: Option<String>,
    pub offline_safe_state_id: Option<String>,
    pub tamper_evidence_ref: Option<String>,
    pub deterministic_log_ref: Option<String>,
}

impl SafetyGate {
    pub fn industrial_l3(
        approval_id: &str,
        physical_interlock_id: &str,
        emergency_stop_id: &str,
        offline_safe_state_id: &str,
        tamper_evidence_ref: &str,
        deterministic_log_ref: &str,
    ) -> Self {
        Self {
            approval_id: Some(approval_id.to_string()),
            physical_interlock_id: Some(physical_interlock_id.to_string()),
            emergency_stop_id: Some(emergency_stop_id.to_string()),
            offline_safe_state_id: Some(offline_safe_state_id.to_string()),
            tamper_evidence_ref: Some(tamper_evidence_ref.to_string()),
            deterministic_log_ref: Some(deterministic_log_ref.to_string()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SafetyDecision {
    pub status: SafetyDecisionStatus,
    pub reason: String,
    pub action_class: ActionClass,
    pub safety_level: SafetyLevel,
    pub approval_required: bool,
    pub approval_present: bool,
    pub physical_interlock_required: bool,
    pub physical_interlock_present: bool,
    pub emergency_stop_required: bool,
    pub emergency_stop_present: bool,
    pub offline_safe_state_required: bool,
    pub offline_safe_state_present: bool,
    pub tamper_evidence_required: bool,
    pub tamper_evidence_present: bool,
    pub deterministic_log_required: bool,
    pub deterministic_log_present: bool,
    pub deterministic_log_digest: String,
    pub decided_at: DateTime<Utc>,
}

impl SafetyDecision {
    pub fn allows_execution(&self) -> bool {
        self.status == SafetyDecisionStatus::Allowed
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Command {
    pub command_id: String,
    pub command_type: CommandType,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
    #[serde(default)]
    pub action_class: ActionClass,
    #[serde(default)]
    pub safety_level: SafetyLevel,
    #[serde(default)]
    pub approval_required: bool,
    #[serde(default)]
    pub physical_interlock_required: bool,
    #[serde(default)]
    pub emergency_stop_required: bool,
    #[serde(default)]
    pub offline_safe_state_required: bool,
    #[serde(default)]
    pub tamper_evidence_required: bool,
    #[serde(default)]
    pub deterministic_log_required: bool,
    #[serde(default)]
    pub safety_gate: Option<SafetyGate>,
    #[serde(default)]
    pub safety_decision: Option<SafetyDecision>,
    pub status: CommandStatus,
    pub name: String,
    pub payload: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub timeout_ms: u64,
    pub priority: u32,
    pub source: String,
    pub target_agin: String,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub acked_at: Option<DateTime<Utc>>,
    pub result: Option<CommandResult>,
    pub retry_count: u32,
    pub max_retries: u32,
    pub metadata: HashMap<String, String>,
}

impl Command {
    fn default_action_class(command_type: CommandType) -> ActionClass {
        match command_type {
            CommandType::Shell => ActionClass::ShellCommand,
            CommandType::IndustrialControl => ActionClass::IndustrialControl,
            CommandType::PhysicalControl => ActionClass::PhysicalControl,
            CommandType::ConfigUpdate
            | CommandType::AgentXLlmConfigure
            | CommandType::AgentXLlmComplete
            | CommandType::FleetDeploymentInstall
            | CommandType::FleetDeploymentRollback
            | CommandType::HostSecurityAudit
            | CommandType::HostSecurityManage
            | CommandType::HostFirewallAudit
            | CommandType::HostSshPolicyCheck
            | CommandType::HostPatchPolicyManage
            | CommandType::Upgrade
            | CommandType::Restart
            | CommandType::Diagnostic
            | CommandType::Custom => ActionClass::LocalRuntime,
        }
    }

    fn default_safety_level(command_type: CommandType) -> SafetyLevel {
        match command_type {
            CommandType::IndustrialControl | CommandType::PhysicalControl => SafetyLevel::HighRisk,
            CommandType::Restart
            | CommandType::Upgrade
            | CommandType::HostSecurityManage
            | CommandType::HostPatchPolicyManage => SafetyLevel::Guarded,
            CommandType::Shell
            | CommandType::ConfigUpdate
            | CommandType::AgentXLlmConfigure
            | CommandType::AgentXLlmComplete
            | CommandType::FleetDeploymentInstall
            | CommandType::FleetDeploymentRollback
            | CommandType::HostSecurityAudit
            | CommandType::HostFirewallAudit
            | CommandType::HostSshPolicyCheck
            | CommandType::Diagnostic
            | CommandType::Custom => SafetyLevel::Standard,
        }
    }

    fn requires_industrial_safety_gate(command_type: CommandType) -> bool {
        matches!(
            command_type,
            CommandType::IndustrialControl | CommandType::PhysicalControl
        )
    }

    pub fn new(command_type: CommandType, name: &str, payload: &str, target_agin: &str) -> Self {
        Self {
            command_id: format!("cmd-{}", uuid::Uuid::new_v4()),
            command_type,
            runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
            action_class: Self::default_action_class(command_type),
            safety_level: Self::default_safety_level(command_type),
            approval_required: Self::requires_industrial_safety_gate(command_type),
            physical_interlock_required: Self::requires_industrial_safety_gate(command_type),
            emergency_stop_required: Self::requires_industrial_safety_gate(command_type),
            offline_safe_state_required: Self::requires_industrial_safety_gate(command_type),
            tamper_evidence_required: Self::requires_industrial_safety_gate(command_type),
            deterministic_log_required: Self::requires_industrial_safety_gate(command_type),
            safety_gate: None,
            safety_decision: None,
            status: CommandStatus::Pending,
            name: name.to_string(),
            payload: payload.to_string(),
            args: Vec::new(),
            env: HashMap::new(),
            timeout_ms: 30_000,
            priority: 0,
            source: "platform".to_string(),
            target_agin: target_agin.to_string(),
            created_at: Utc::now(),
            started_at: None,
            completed_at: None,
            expires_at: None,
            acked_at: None,
            result: None,
            retry_count: 0,
            max_retries: 3,
            metadata: HashMap::new(),
        }
    }

    pub fn with_args(mut self, args: Vec<&str>) -> Self {
        self.args = args.into_iter().map(|a| a.to_string()).collect();
        self
    }

    pub fn with_env(mut self, key: &str, value: &str) -> Self {
        self.env.insert(key.to_string(), value.to_string());
        self
    }

    pub fn with_timeout(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = timeout_ms;
        self
    }

    pub fn with_priority(mut self, priority: u32) -> Self {
        self.priority = priority;
        self
    }

    pub fn with_source(mut self, source: &str) -> Self {
        self.source = source.to_string();
        self
    }

    pub fn with_expiry(mut self, ttl_seconds: u64) -> Self {
        self.expires_at = Some(self.created_at + chrono::Duration::seconds(ttl_seconds as i64));
        self
    }

    pub fn with_max_retries(mut self, max_retries: u32) -> Self {
        self.max_retries = max_retries;
        self
    }

    pub fn with_metadata(mut self, key: &str, value: &str) -> Self {
        self.metadata.insert(key.to_string(), value.to_string());
        self
    }

    pub fn with_runtime_profile(mut self, runtime_profile: RuntimeProfileMetadata) -> Self {
        self.runtime_profile = runtime_profile;
        self.safety_decision = None;
        self
    }

    pub fn with_action_class(mut self, action_class: ActionClass) -> Self {
        self.action_class = action_class;
        self.safety_decision = None;
        self
    }

    pub fn with_safety_level(mut self, safety_level: SafetyLevel) -> Self {
        self.safety_level = safety_level;
        self.safety_decision = None;
        self
    }

    pub fn with_safety_requirements(
        mut self,
        approval_required: bool,
        physical_interlock_required: bool,
        emergency_stop_required: bool,
        offline_safe_state_required: bool,
        tamper_evidence_required: bool,
        deterministic_log_required: bool,
    ) -> Self {
        self.approval_required = approval_required;
        self.physical_interlock_required = physical_interlock_required;
        self.emergency_stop_required = emergency_stop_required;
        self.offline_safe_state_required = offline_safe_state_required;
        self.tamper_evidence_required = tamper_evidence_required;
        self.deterministic_log_required = deterministic_log_required;
        self.safety_decision = None;
        self
    }

    pub fn with_safety_gate(mut self, safety_gate: SafetyGate) -> Self {
        self.safety_gate = Some(safety_gate);
        self.safety_decision = None;
        self
    }

    pub fn evaluate_safety(&mut self) -> SafetyDecision {
        let high_risk_industrial = self.safety_level == SafetyLevel::HighRisk
            && matches!(
                self.action_class,
                ActionClass::IndustrialControl | ActionClass::PhysicalControl
            );
        let approval_required = self.approval_required || high_risk_industrial;
        let physical_interlock_required = self.physical_interlock_required || high_risk_industrial;
        let emergency_stop_required = self.emergency_stop_required || high_risk_industrial;
        let offline_safe_state_required = self.offline_safe_state_required || high_risk_industrial;
        let tamper_evidence_required = self.tamper_evidence_required || high_risk_industrial;
        let deterministic_log_required = self.deterministic_log_required || high_risk_industrial;

        let gate = self.safety_gate.as_ref();
        let approval_present = gate.and_then(|g| g.approval_id.as_ref()).is_some();
        let physical_interlock_present = gate
            .and_then(|g| g.physical_interlock_id.as_ref())
            .is_some();
        let emergency_stop_present = gate.and_then(|g| g.emergency_stop_id.as_ref()).is_some();
        let offline_safe_state_present = gate
            .and_then(|g| g.offline_safe_state_id.as_ref())
            .is_some();
        let tamper_evidence_present = gate.and_then(|g| g.tamper_evidence_ref.as_ref()).is_some();
        let deterministic_log_present = gate
            .and_then(|g| g.deterministic_log_ref.as_ref())
            .is_some();

        let mut missing = Vec::new();
        if approval_required && !approval_present {
            missing.push("approval");
        }
        if physical_interlock_required && !physical_interlock_present {
            missing.push("physical_interlock");
        }
        if emergency_stop_required && !emergency_stop_present {
            missing.push("emergency_stop");
        }
        if offline_safe_state_required && !offline_safe_state_present {
            missing.push("offline_safe_state");
        }
        if tamper_evidence_required && !tamper_evidence_present {
            missing.push("tamper_evidence");
        }
        if deterministic_log_required && !deterministic_log_present {
            missing.push("deterministic_log");
        }

        let (status, reason) = if missing.is_empty() {
            (
                SafetyDecisionStatus::Allowed,
                "safety gate satisfied for action".to_string(),
            )
        } else {
            (
                SafetyDecisionStatus::Rejected,
                format!("missing safety gate component(s): {}", missing.join(", ")),
            )
        };

        let decision = SafetyDecision {
            status,
            reason,
            action_class: self.action_class,
            safety_level: self.safety_level,
            approval_required,
            approval_present,
            physical_interlock_required,
            physical_interlock_present,
            emergency_stop_required,
            emergency_stop_present,
            offline_safe_state_required,
            offline_safe_state_present,
            tamper_evidence_required,
            tamper_evidence_present,
            deterministic_log_required,
            deterministic_log_present,
            deterministic_log_digest: self.deterministic_log_digest(),
            decided_at: Utc::now(),
        };
        self.safety_decision = Some(decision.clone());
        decision
    }

    fn deterministic_log_digest(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(self.command_id.as_bytes());
        hasher.update(format!("{:?}", self.command_type).as_bytes());
        hasher.update(format!("{:?}", self.action_class).as_bytes());
        hasher.update(format!("{:?}", self.safety_level).as_bytes());
        hasher.update(self.runtime_profile.schema_version.as_bytes());
        hasher.update(self.name.as_bytes());
        hasher.update(self.payload.as_bytes());
        hasher.update(self.target_agin.as_bytes());
        for arg in &self.args {
            hasher.update(arg.as_bytes());
        }
        if let Some(gate) = &self.safety_gate {
            for value in [
                gate.approval_id.as_ref(),
                gate.physical_interlock_id.as_ref(),
                gate.emergency_stop_id.as_ref(),
                gate.offline_safe_state_id.as_ref(),
                gate.tamper_evidence_ref.as_ref(),
                gate.deterministic_log_ref.as_ref(),
            ]
            .into_iter()
            .flatten()
            {
                hasher.update(value.as_bytes());
            }
        }
        hex::encode(hasher.finalize())
    }

    pub fn is_expired(&self) -> bool {
        self.expires_at.map(|exp| Utc::now() > exp).unwrap_or(false)
    }

    pub fn can_retry(&self) -> bool {
        self.retry_count < self.max_retries
    }

    pub fn mark_running(&mut self) {
        self.status = CommandStatus::Running;
        self.started_at = Some(Utc::now());
    }

    pub fn mark_acked(&mut self) {
        self.status = CommandStatus::Acked;
        self.acked_at = Some(Utc::now());
    }

    pub fn mark_completed(&mut self, result: CommandResult) {
        self.status = CommandStatus::Completed;
        self.completed_at = Some(Utc::now());
        self.result = Some(result);
    }

    pub fn mark_failed(&mut self, error: &str) {
        self.status = CommandStatus::Failed;
        self.completed_at = Some(Utc::now());
        self.result = Some(CommandResult {
            exit_code: -1,
            stdout: String::new(),
            stderr: error.to_string(),
            duration_ms: self
                .started_at
                .map(|s| (Utc::now() - s).num_milliseconds() as u64)
                .unwrap_or(0),
            runtime_profile: self.runtime_profile.clone(),
        });
    }

    pub fn mark_cancelled(&mut self) {
        self.status = CommandStatus::Cancelled;
        self.completed_at = Some(Utc::now());
    }

    pub fn increment_retry(&mut self) {
        self.retry_count += 1;
        self.status = CommandStatus::Pending;
        self.started_at = None;
        self.completed_at = None;
        self.result = None;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CommandResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
}

impl CommandResult {
    pub fn success(stdout: &str, duration_ms: u64) -> Self {
        Self {
            exit_code: 0,
            stdout: stdout.to_string(),
            stderr: String::new(),
            duration_ms,
            runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
        }
    }

    pub fn failure(exit_code: i32, stderr: &str, duration_ms: u64) -> Self {
        Self {
            exit_code,
            stdout: String::new(),
            stderr: stderr.to_string(),
            duration_ms,
            runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
        }
    }

    pub fn is_success(&self) -> bool {
        self.exit_code == 0
    }
}

pub fn host_governance_actions(capability_id: &str, template: &str) -> serde_json::Value {
    match capability_id {
        "host.firewall.audit" => json!([
            {"action": "inspect_default_policy", "target": "ufw_or_host_firewall", "template": template},
            {"action": "inspect_allowed_overlay_peers", "target": "encrypted_overlay", "template": template},
            {"action": "hash_firewall_state", "target": "audit_evidence", "template": template}
        ]),
        "host.ssh.policy.check" => json!([
            {"action": "verify_key_only_login", "target": "sshd_config", "template": template},
            {"action": "verify_password_auth_disabled", "target": "sshd_config", "template": template},
            {"action": "record_known_host_fingerprint", "target": "host_identity", "template": template}
        ]),
        "host.patch.policy.manage" => json!([
            {"action": "evaluate_patch_window", "target": "os_packages", "template": template},
            {"action": "plan_security_updates", "target": "package_manager", "template": template},
            {"action": "prepare_rollback_hint", "target": "backup_restore", "template": template}
        ]),
        _ => json!([
            {"action": "evaluate_ssh_policy", "target": "sshd_config", "template": template},
            {"action": "evaluate_firewall_policy", "target": "host_firewall", "template": template},
            {"action": "evaluate_patch_policy", "target": "os_packages", "template": template},
            {"action": "collect_redacted_evidence", "target": "audit_evidence", "template": template}
        ]),
    }
}

pub fn firewall_policy_templates() -> serde_json::Value {
    json!({
        "single_node_internal_conservative": {
            "default_public_ingress": "deny",
            "allowed_sources": ["local_operator", "encrypted_overlay_peer"],
            "allowed_services": ["ssh", "enterprise_os_api", "agentx_runtime_health"],
            "rollback": "restore_previous_firewall_snapshot"
        },
        "single_node_private": {
            "default_public_ingress": "deny",
            "allowed_sources": ["localhost", "encrypted_overlay_peer"],
            "allowed_services": ["ssh", "postgres_local", "redis_local", "redpanda_local"],
            "rollback": "restore_previous_firewall_snapshot"
        },
        "encrypted_interconnect_node": {
            "default_public_ingress": "deny",
            "allowed_sources": ["wireguard_or_headscale_peer"],
            "allowed_services": ["enterprise_os_api", "agentx_command_poll", "receipt_upload"],
            "rollback": "revoke_peer_routes_and_restore_snapshot"
        },
        "public_entrypoint": {
            "default_public_ingress": "deny_except_declared",
            "allowed_sources": ["internet", "encrypted_overlay_peer"],
            "allowed_services": ["http", "https", "ssh_overlay_only"],
            "rollback": "close_public_ports_and_restore_snapshot"
        },
        "customer_cluster": {
            "default_public_ingress": "deny",
            "allowed_sources": ["cluster_peer", "operator_overlay_peer"],
            "allowed_services": ["service_mesh", "health_check", "receipt_upload"],
            "rollback": "restore_cluster_policy_revision"
        }
    })
}
