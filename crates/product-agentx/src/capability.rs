use crate::command::{ActionClass, CommandType, SafetyLevel};
use crate::manifest::RuntimeProfileMetadata;
use crate::memory::{MemoryEntry, MemoryManager, MemoryPriority, MemoryType};
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityType {
    Skill,
    Tool,
    Knowledge,
    MemorySnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityCategory {
    Observe,
    Configure,
    Compute,
    Communicate,
    Actuate,
    IndustrialControl,
    PhysicalControl,
}

impl Default for CapabilityCategory {
    fn default() -> Self {
        Self::Observe
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CapabilitySafetyDeclaration {
    pub action_class: ActionClass,
    pub safety_level: SafetyLevel,
    pub approval_required: bool,
    pub physical_interlock_required: bool,
    pub emergency_stop_required: bool,
    pub offline_safe_state_required: bool,
    pub tamper_evidence_required: bool,
    pub deterministic_log_required: bool,
}

impl CapabilitySafetyDeclaration {
    pub fn observe() -> Self {
        Self {
            action_class: ActionClass::LocalRuntime,
            safety_level: SafetyLevel::Standard,
            approval_required: false,
            physical_interlock_required: false,
            emergency_stop_required: false,
            offline_safe_state_required: false,
            tamper_evidence_required: false,
            deterministic_log_required: false,
        }
    }

    pub fn for_category(category: CapabilityCategory) -> Self {
        match category {
            CapabilityCategory::IndustrialControl => Self {
                action_class: ActionClass::IndustrialControl,
                safety_level: SafetyLevel::HighRisk,
                approval_required: true,
                physical_interlock_required: true,
                emergency_stop_required: true,
                offline_safe_state_required: true,
                tamper_evidence_required: true,
                deterministic_log_required: true,
            },
            CapabilityCategory::PhysicalControl => Self {
                action_class: ActionClass::PhysicalControl,
                safety_level: SafetyLevel::HighRisk,
                approval_required: true,
                physical_interlock_required: true,
                emergency_stop_required: true,
                offline_safe_state_required: true,
                tamper_evidence_required: true,
                deterministic_log_required: true,
            },
            CapabilityCategory::Actuate => Self {
                action_class: ActionClass::LocalRuntime,
                safety_level: SafetyLevel::Guarded,
                approval_required: true,
                physical_interlock_required: false,
                emergency_stop_required: false,
                offline_safe_state_required: true,
                tamper_evidence_required: true,
                deterministic_log_required: true,
            },
            _ => Self::observe(),
        }
    }

    pub fn is_complete_for_category(&self, category: CapabilityCategory) -> bool {
        match category {
            CapabilityCategory::Observe
            | CapabilityCategory::Configure
            | CapabilityCategory::Compute
            | CapabilityCategory::Communicate => true,
            CapabilityCategory::Actuate => {
                self.approval_required
                    && self.offline_safe_state_required
                    && self.tamper_evidence_required
                    && self.deterministic_log_required
            }
            CapabilityCategory::IndustrialControl | CapabilityCategory::PhysicalControl => {
                self.approval_required
                    && self.physical_interlock_required
                    && self.emergency_stop_required
                    && self.offline_safe_state_required
                    && self.tamper_evidence_required
                    && self.deterministic_log_required
            }
        }
    }
}

impl Default for CapabilitySafetyDeclaration {
    fn default() -> Self {
        Self::observe()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CapabilityBinding {
    pub capability_id: String,
    pub handler_kind: String,
    pub command_type: Option<CommandType>,
    pub tool_id: Option<String>,
    pub safety_aware: bool,
    pub registered_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CapabilityDescriptor {
    pub capability_id: String,
    pub name: String,
    pub capability_type: CapabilityType,
    pub version: String,
    pub description: String,
    pub source_path: Option<String>,
    pub enabled: bool,
    pub loaded_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub category: CapabilityCategory,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
    #[serde(default)]
    pub safety: CapabilitySafetyDeclaration,
    #[serde(default)]
    pub resource_budget: Option<serde_json::Value>,
    #[serde(default)]
    pub transport: Option<serde_json::Value>,
    #[serde(default)]
    pub binding: Option<CapabilityBinding>,
    #[serde(default)]
    pub evidence_requirements: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SkillLoadRequest {
    pub skill_id: String,
    pub skill_name: String,
    pub source_path: String,
    pub config: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SkillLoadResult {
    pub skill_id: String,
    pub success: bool,
    pub message: String,
    pub loaded_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionStatus {
    Completed,
    Rejected,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SkillRunRequest {
    pub skill_id: Option<String>,
    pub task_id: Option<String>,
    pub agin: String,
    pub scenario: String,
    pub context: serde_json::Value,
    pub memory_refs: Vec<String>,
    pub available_tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExecutionPlanStep {
    pub step_id: String,
    pub action: String,
    pub capability_ref: String,
    pub command_type: Option<CommandType>,
    pub safety: CapabilitySafetyDeclaration,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExecutionPlan {
    pub plan_id: String,
    pub task_id: Option<String>,
    pub skill_id: String,
    pub steps: Vec<ExecutionPlanStep>,
    pub memory_refs: Vec<String>,
    pub capability_refs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExecutionStepReceipt {
    pub step_id: String,
    pub capability_ref: String,
    pub status: ExecutionStatus,
    pub policy_decision_ref: Option<String>,
    pub command_result_ref: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExecutionReceipt {
    pub receipt_id: String,
    pub plan_id: String,
    pub task_id: Option<String>,
    pub status: ExecutionStatus,
    pub step_receipts: Vec<ExecutionStepReceipt>,
    pub evidence_refs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SkillRunReceipt {
    pub receipt_id: String,
    pub task_id: Option<String>,
    pub skill_id: String,
    pub status: ExecutionStatus,
    pub executed_steps: Vec<ExecutionStepReceipt>,
    pub memory_refs: Vec<String>,
    pub capability_refs: Vec<String>,
    pub command_result_refs: Vec<String>,
    pub policy_decision_refs: Vec<String>,
    pub evidence_refs: Vec<String>,
    pub procedural_memory_ref: Option<String>,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityDoctorStatus {
    Passed,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CapabilityDoctorReport {
    pub agin: String,
    pub status: CapabilityDoctorStatus,
    pub findings: Vec<String>,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
struct ResolvedCapabilityBinding {
    capability_ref: String,
    category: CapabilityCategory,
    command_type: Option<CommandType>,
    safety: CapabilitySafetyDeclaration,
}

fn category_for_action_class(action_class: ActionClass) -> CapabilityCategory {
    match action_class {
        ActionClass::IndustrialControl => CapabilityCategory::IndustrialControl,
        ActionClass::PhysicalControl => CapabilityCategory::PhysicalControl,
        ActionClass::ShellCommand | ActionClass::LocalRuntime => CapabilityCategory::Observe,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MemorySnapshotRef {
    pub snapshot_id: String,
    pub created_at: DateTime<Utc>,
    pub size_bytes: u64,
    pub checksum: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ToolRegistration {
    pub tool_id: String,
    pub tool_name: String,
    pub tool_type: String,
    pub endpoint: Option<String>,
    pub config: Option<serde_json::Value>,
    pub registered_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CapabilityBootstrapReport {
    pub agin: String,
    pub skills_loaded: u32,
    pub tools_registered: u32,
    pub knowledge_loaded: u32,
    pub memory_snapshots: u32,
    pub errors: Vec<String>,
    pub bootstrapped_at: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum CapabilityError {
    #[error("skill not found: {0}")]
    SkillNotFound(String),
    #[error("skill load failed: {0}")]
    SkillLoadFailed(String),
    #[error("skill validation failed: {0}")]
    SkillValidationFailed(String),
    #[error("skill execution failed: {0}")]
    SkillExecutionFailed(String),
    #[error("capability unsafe: {0}")]
    CapabilityUnsafe(String),
    #[error("tool not found: {0}")]
    ToolNotFound(String),
    #[error("tool registration failed: {0}")]
    ToolRegistrationFailed(String),
    #[error("snapshot not found: {0}")]
    SnapshotNotFound(String),
    #[error("snapshot load failed: {0}")]
    SnapshotLoadFailed(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}

pub struct CapabilityBootstrap {
    storage_path: PathBuf,
    capabilities: Vec<CapabilityDescriptor>,
    tools: Vec<ToolRegistration>,
    snapshots: Vec<MemorySnapshotRef>,
    skills: Vec<agent_skill::SkillEntity>,
}

impl CapabilityBootstrap {
    pub fn new(storage_path: PathBuf) -> Self {
        Self {
            storage_path,
            capabilities: Vec::new(),
            tools: Vec::new(),
            snapshots: Vec::new(),
            skills: Vec::new(),
        }
    }

    pub fn capabilities_path(&self) -> PathBuf {
        self.storage_path.join("capabilities.json")
    }

    pub fn tools_path(&self) -> PathBuf {
        self.storage_path.join("tools.json")
    }

    pub fn snapshots_path(&self) -> PathBuf {
        self.storage_path.join("snapshots.json")
    }

    pub fn skills_path(&self) -> PathBuf {
        self.storage_path.join("skills.json")
    }

    pub fn load_skill(
        &mut self,
        request: SkillLoadRequest,
    ) -> Result<SkillLoadResult, CapabilityError> {
        let source = PathBuf::from(&request.source_path);
        if !source.exists() {
            return Err(CapabilityError::SkillNotFound(request.source_path));
        }
        let skill_data = std::fs::read_to_string(&source)?;
        let skill: agent_skill::SkillEntity = serde_json::from_str(&skill_data)?;
        self.validate_skill_entity(&request, &skill)?;

        let descriptor = CapabilityDescriptor {
            capability_id: request.skill_id.clone(),
            name: request.skill_name.clone(),
            capability_type: CapabilityType::Skill,
            version: skill.version.to_string(),
            description: skill.description.clone(),
            source_path: Some(request.source_path),
            enabled: true,
            loaded_at: Some(Utc::now()),
            category: CapabilityCategory::Compute,
            runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
            safety: CapabilitySafetyDeclaration::observe(),
            resource_budget: None,
            transport: None,
            binding: None,
            evidence_requirements: vec!["runtime_receipt".to_string()],
        };

        self.skills.retain(|item| item.skill_id != skill.skill_id);
        self.skills.push(skill);
        self.capabilities
            .retain(|item| item.capability_id != request.skill_id);
        self.capabilities.push(descriptor);

        let result = SkillLoadResult {
            skill_id: request.skill_id,
            success: true,
            message: "Skill loaded successfully".to_string(),
            loaded_at: Utc::now(),
        };

        self.save_capabilities()?;
        self.save_skills()?;
        Ok(result)
    }

    pub fn load_skill_from_file(
        &mut self,
        source_path: String,
    ) -> Result<SkillLoadResult, CapabilityError> {
        let source = PathBuf::from(&source_path);
        if !source.exists() {
            return Err(CapabilityError::SkillNotFound(source_path));
        }
        let skill_data = std::fs::read_to_string(&source)?;
        let skill: agent_skill::SkillEntity = serde_json::from_str(&skill_data)?;
        self.load_skill(SkillLoadRequest {
            skill_id: skill.skill_id,
            skill_name: skill.name,
            source_path,
            config: None,
        })
    }

    fn validate_skill_entity(
        &self,
        request: &SkillLoadRequest,
        skill: &agent_skill::SkillEntity,
    ) -> Result<(), CapabilityError> {
        if skill.skill_id != request.skill_id {
            return Err(CapabilityError::SkillValidationFailed(format!(
                "skill_id mismatch: request={} entity={}",
                request.skill_id, skill.skill_id
            )));
        }
        if skill.state != agent_skill::SkillState::Active
            && skill.state != agent_skill::SkillState::Draft
        {
            return Err(CapabilityError::SkillValidationFailed(
                "only active or draft SkillEntity can be loaded into AgentX runtime"
                    .to_string(),
            ));
        }
        if skill.steps.is_empty() {
            return Err(CapabilityError::SkillValidationFailed(
                "skill must contain at least one executable step".to_string(),
            ));
        }
        for step in &skill.steps {
            if step.action.trim().is_empty() {
                return Err(CapabilityError::SkillValidationFailed(format!(
                    "step {} has empty action",
                    step.step_id
                )));
            }
            let binding = self.binding_for_action(&step.action);
            if binding.is_none() {
                return Err(CapabilityError::SkillValidationFailed(format!(
                    "step {} action {} has no registered capability binding",
                    step.step_id, step.action
                )));
            }
            let binding = binding.unwrap();
            if matches!(
                binding.category,
                CapabilityCategory::Actuate
                    | CapabilityCategory::IndustrialControl
                    | CapabilityCategory::PhysicalControl
            ) && !binding.safety.is_complete_for_category(binding.category)
            {
                return Err(CapabilityError::CapabilityUnsafe(format!(
                    "step {} action {} requires safety-aware capability declaration",
                    step.step_id, step.action
                )));
            }
        }
        Ok(())
    }

    pub fn register_tool(&mut self, tool: ToolRegistration) -> Result<(), CapabilityError> {
        self.tools.push(tool);
        self.save_tools()?;
        Ok(())
    }

    pub fn register_capability(
        &mut self,
        descriptor: CapabilityDescriptor,
    ) -> Result<(), CapabilityError> {
        self.capabilities
            .retain(|item| item.capability_id != descriptor.capability_id);
        self.capabilities.push(descriptor);
        self.save_capabilities()?;
        Ok(())
    }

    pub fn register_agentx_llm_configure_capability(&mut self) -> Result<(), CapabilityError> {
        self.register_capability(CapabilityDescriptor {
            capability_id: "agentx.llm.configure".to_string(),
            name: "AgentX LLM Configure".to_string(),
            capability_type: CapabilityType::Tool,
            version: "1.0.0".to_string(),
            description: "Controlled AgentX runtime model provider configuration through credential_ref only.".to_string(),
            source_path: None,
            enabled: true,
            loaded_at: Some(Utc::now()),
            category: CapabilityCategory::Configure,
            runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
            safety: CapabilitySafetyDeclaration {
                action_class: ActionClass::LocalRuntime,
                safety_level: SafetyLevel::Guarded,
                approval_required: false,
                physical_interlock_required: false,
                emergency_stop_required: false,
                offline_safe_state_required: false,
                tamper_evidence_required: true,
                deterministic_log_required: true,
            },
            resource_budget: Some(serde_json::json!({
                "risk_level": "L2",
                "secret_boundary": "credential_ref_only",
                "plaintext_secret_allowed": false,
            })),
            transport: Some(serde_json::json!({
                "event_topic": "command.dispatched",
                "receipt_topic": "execution.receipted",
            })),
            binding: Some(CapabilityBinding {
                capability_id: "agentx.llm.configure".to_string(),
                handler_kind: "agentx.runtime.command".to_string(),
                command_type: Some(CommandType::AgentXLlmConfigure),
                tool_id: None,
                safety_aware: true,
                registered_at: Utc::now(),
            }),
            evidence_requirements: vec![
                "agentx_model_config".to_string(),
                "policy_decision".to_string(),
                "runtime_receipt".to_string(),
                "audit_evidence".to_string(),
            ],
        })
    }

    pub fn register_agentx_llm_complete_capability(&mut self) -> Result<(), CapabilityError> {
        self.register_capability(CapabilityDescriptor {
            capability_id: "agentx.llm.complete".to_string(),
            name: "AgentX LLM Complete".to_string(),
            capability_type: CapabilityType::Tool,
            version: "1.0.0".to_string(),
            description:
                "Policy-gated LLM completion through provider/model/base_url/credential_ref."
                    .to_string(),
            source_path: None,
            enabled: true,
            loaded_at: Some(Utc::now()),
            category: CapabilityCategory::Compute,
            runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
            safety: CapabilitySafetyDeclaration {
                action_class: ActionClass::LocalRuntime,
                safety_level: SafetyLevel::Guarded,
                approval_required: false,
                physical_interlock_required: false,
                emergency_stop_required: false,
                offline_safe_state_required: false,
                tamper_evidence_required: true,
                deterministic_log_required: true,
            },
            resource_budget: Some(serde_json::json!({
                "risk_level": "L2",
                "secret_boundary": "credential_ref_only",
                "plaintext_secret_allowed": false,
                "max_tokens_required": true,
            })),
            transport: Some(serde_json::json!({
                "event_topic": "command.dispatched",
                "receipt_topic": "execution.receipted",
            })),
            binding: Some(CapabilityBinding {
                capability_id: "agentx.llm.complete".to_string(),
                handler_kind: "agentx.runtime.command".to_string(),
                command_type: Some(CommandType::AgentXLlmComplete),
                tool_id: None,
                safety_aware: true,
                registered_at: Utc::now(),
            }),
            evidence_requirements: vec![
                "policy_decision".to_string(),
                "execution_receipt".to_string(),
                "audit_evidence".to_string(),
            ],
        })
    }

    pub fn register_host_governance_capabilities(&mut self) -> Result<(), CapabilityError> {
        let specs = [
            (
                "host.security.audit",
                "Host Security Audit",
                CommandType::HostSecurityAudit,
                CapabilityCategory::Observe,
                SafetyLevel::Standard,
                false,
                "Read-only host security audit using the root-owned readonly wrapper with receipt and audit evidence.",
            ),
            (
                "host.security.manage",
                "Host Security Manage",
                CommandType::HostSecurityManage,
                CapabilityCategory::Configure,
                SafetyLevel::Guarded,
                true,
                "Controlled host security planning and approved apply path with receipt, rollback, and audit.",
            ),
            (
                "host.firewall.audit",
                "Host Firewall Audit",
                CommandType::HostFirewallAudit,
                CapabilityCategory::Observe,
                SafetyLevel::Standard,
                false,
                "Read-only host firewall policy audit with redacted evidence and rollback hint.",
            ),
            (
                "host.ssh.policy.check",
                "Host SSH Policy Check",
                CommandType::HostSshPolicyCheck,
                CapabilityCategory::Observe,
                SafetyLevel::Standard,
                false,
                "Read-only SSH policy verification for key-only access, fingerprint pinning, and audit.",
            ),
            (
                "host.patch.policy.manage",
                "Host Patch Policy Manage",
                CommandType::HostPatchPolicyManage,
                CapabilityCategory::Configure,
                SafetyLevel::Guarded,
                true,
                "Controlled patch policy planning with maintenance window, approval, receipt, and rollback hint.",
            ),
        ];

        for (
            capability_id,
            name,
            command_type,
            category,
            safety_level,
            approval_required,
            description,
        ) in specs
        {
            self.register_capability(CapabilityDescriptor {
                capability_id: capability_id.to_string(),
                name: name.to_string(),
                capability_type: CapabilityType::Tool,
                version: "1.0.0".to_string(),
                description: description.to_string(),
                source_path: None,
                enabled: true,
                loaded_at: Some(Utc::now()),
                category,
                runtime_profile: RuntimeProfileMetadata::fleet_node_agent(),
                safety: CapabilitySafetyDeclaration {
                    action_class: ActionClass::LocalRuntime,
                    safety_level,
                    approval_required,
                    physical_interlock_required: false,
                    emergency_stop_required: false,
                    offline_safe_state_required: approval_required,
                    tamper_evidence_required: true,
                    deterministic_log_required: true,
                },
                resource_budget: Some(serde_json::json!({
                    "risk_level": if approval_required { "L3" } else { "L1" },
                    "free_shell_generalization": "forbidden",
                    "plaintext_secret_allowed": false,
                })),
                transport: Some(serde_json::json!({
                    "event_topic": "command.dispatched",
                    "receipt_topic": "execution.receipted",
                    "audit_topic": "audit.evidence.created",
                })),
                binding: Some(CapabilityBinding {
                    capability_id: capability_id.to_string(),
                    handler_kind: "agentx.runtime.command".to_string(),
                    command_type: Some(command_type),
                    tool_id: None,
                    safety_aware: true,
                    registered_at: Utc::now(),
                }),
                evidence_requirements: vec![
                    "plan".to_string(),
                    "policy_decision".to_string(),
                    "applied_diff".to_string(),
                    "rollback_hint".to_string(),
                    "runtime_receipt".to_string(),
                    "audit_evidence".to_string(),
                ],
            })?;
        }

        Ok(())
    }

    /// 注册软件生态 / 网络能力（H-1..H-4·让 agent 自知可装包/起应用/配热点/挂网盘）。
    ///
    /// 设计纪律（与 host governance 同范式）：
    ///   - 感知类（list flatpak / list 应用 / list 远端挂载 / read 热点配置）= Observe·只读·无审批；
    ///   - 执行类（装 flatpak 包 / 起应用 / 配热点 / 挂远端共享）= Configure/Actuate·**经现有
    ///     Shell 能力 + 安全门 + 审计执行**（free_shell_generalization=forbidden·命令由
    ///     `software_ecosystem::build_*_command` 构造·不放任 agent 自由 shell）。
    ///   - command_type 留 None：这些不引入新的 CommandType 变体（不动 agentx-soul 枚举），
    ///     感知走本地纯函数采集·执行复用 Shell 能力。handler_kind 标 perception / shell.gated。
    pub fn register_software_ecosystem_capabilities(&mut self) -> Result<(), CapabilityError> {
        // (capability_id, name, category, safety_level, approval_required, handler_kind, description)
        let specs = [
            (
                "software.flatpak.list",
                "Flatpak Apps List",
                CapabilityCategory::Observe,
                SafetyLevel::Standard,
                false,
                "software_ecosystem.perception",
                "Read-only listing of installed flatpak applications via local perception (flatpak list).",
            ),
            (
                "software.flatpak.install",
                "Flatpak Install",
                CapabilityCategory::Actuate,
                SafetyLevel::Guarded,
                true,
                "shell.gated",
                "Install a third-party flatpak package through the gated Shell capability (flatpak install) with approval, receipt, and audit.",
            ),
            (
                "software.app.list",
                "Installed Apps List",
                CapabilityCategory::Observe,
                SafetyLevel::Standard,
                false,
                "software_ecosystem.perception",
                "Read-only listing of installed desktop applications by parsing .desktop entries.",
            ),
            (
                "software.app.launch",
                "App Launch",
                CapabilityCategory::Actuate,
                SafetyLevel::Guarded,
                true,
                "shell.gated",
                "Launch an installed application through the gated Shell capability (agent-native conversational launch) with receipt and audit.",
            ),
            (
                "network.hotspot.status",
                "Hotspot Status",
                CapabilityCategory::Observe,
                SafetyLevel::Standard,
                false,
                "software_ecosystem.perception",
                "Read-only hotspot (hostapd) configuration status; never returns plaintext passphrase.",
            ),
            (
                "network.hotspot.configure",
                "Hotspot Configure",
                CapabilityCategory::Configure,
                SafetyLevel::Guarded,
                true,
                "shell.gated",
                "Configure and bring up a wireless hotspot (write hostapd.conf + start service) through firstboot/conversation and the gated Shell capability.",
            ),
            (
                "network.share.list",
                "Remote Shares List",
                CapabilityCategory::Observe,
                SafetyLevel::Standard,
                false,
                "software_ecosystem.perception",
                "Read-only listing of mounted remote shares (nfs/sshfs/cifs) by parsing /proc/mounts.",
            ),
            (
                "network.share.mount",
                "Remote Share Mount",
                CapabilityCategory::Actuate,
                SafetyLevel::Guarded,
                true,
                "shell.gated",
                "Mount a remote file share (nfs/sshfs/cifs) through the gated Shell capability with approval, receipt, and audit.",
            ),
        ];

        for (capability_id, name, category, safety_level, approval_required, handler_kind, description) in
            specs
        {
            self.register_capability(CapabilityDescriptor {
                capability_id: capability_id.to_string(),
                name: name.to_string(),
                capability_type: CapabilityType::Tool,
                version: "1.0.0".to_string(),
                description: description.to_string(),
                source_path: None,
                enabled: true,
                loaded_at: Some(Utc::now()),
                category,
                runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
                safety: CapabilitySafetyDeclaration {
                    action_class: ActionClass::LocalRuntime,
                    safety_level,
                    approval_required,
                    physical_interlock_required: false,
                    emergency_stop_required: false,
                    // Observe 类无需离线安全态；执行类要求离线安全态 + 审批（满足 Actuate 完整性门）。
                    offline_safe_state_required: approval_required,
                    tamper_evidence_required: approval_required,
                    deterministic_log_required: approval_required,
                },
                resource_budget: Some(serde_json::json!({
                    "risk_level": if approval_required { "L2" } else { "L1" },
                    // 执行类经 Shell 能力跑「构造好的」命令·禁止自由 shell 泛化。
                    "free_shell_generalization": "forbidden",
                    "plaintext_secret_allowed": false,
                })),
                transport: Some(serde_json::json!({
                    "event_topic": "command.dispatched",
                    "receipt_topic": "execution.receipted",
                    "audit_topic": "audit.evidence.created",
                })),
                binding: Some(CapabilityBinding {
                    capability_id: capability_id.to_string(),
                    handler_kind: handler_kind.to_string(),
                    // 不引入新 CommandType；感知走本地采集·执行复用 Shell 能力。
                    command_type: None,
                    tool_id: None,
                    safety_aware: true,
                    registered_at: Utc::now(),
                }),
                evidence_requirements: if approval_required {
                    vec![
                        "policy_decision".to_string(),
                        "runtime_receipt".to_string(),
                        "audit_evidence".to_string(),
                    ]
                } else {
                    vec!["runtime_receipt".to_string()]
                },
            })?;
        }

        Ok(())
    }

    /// F（多用户认证）+ G（外设：摄像头 / 打印 / 扫描）能力声明注册。
    ///
    /// 范式：与 `register_host_governance_capabilities` 同款——能力描述符 + 安全声明 +
    /// transport/audit 主题 + 证据要求，让 agent **自知**这些能力存在（list_capabilities 可见）。
    /// build-iso 侧负责把对应 OS 包（shadow/login/PAM/fprintd/v4l2/cups/sane）烤进 rootfs，
    /// 让能力**底座可用**；本函数只声明能力 + 最小钩子（command_type=None：dedicated 执行器
    /// 走通用 host shell-out 范式，**专用执行命令待补**——诚实标「能力可用·专用面待补」）。
    ///
    /// 优先级说明：AgentOS X 当前是单 operator OS，F 多用户优先级低（做最小可用声明）；
    /// G 外设是 agent 日常办公能力（拍照 / 打印 / 扫描配 Paperless），范式下能力即可用。
    pub fn register_device_and_user_capabilities(&mut self) -> Result<(), CapabilityError> {
        // (capability_id, name, category, safety_level, approval_required, description)
        // approval_required=true → Configure/Actuate 类（改用户/组、解锁、打印、拍照）走审批 + 离线安全态 + 证据；
        // approval_required=false → Observe 类（列用户、查打印队列、列摄像头设备）只读免审批。
        let specs = [
            // ── F-1 用户 / 组管理（useradd/groupadd/usermod·当前单 operator·加多用户能力）──
            (
                "host.user.list",
                "Host User/Group List",
                CapabilityCategory::Observe,
                SafetyLevel::Standard,
                false,
                "Read-only enumeration of local users and groups (getent passwd/group) with redacted evidence.",
            ),
            (
                "host.user.manage",
                "Host User/Group Manage",
                CapabilityCategory::Configure,
                SafetyLevel::Guarded,
                true,
                "Controlled local user/group lifecycle (useradd/groupadd/usermod) on the single-operator OS with approval, receipt, and audit. Dedicated executor pending; declared capability so the agent self-knows multi-user management is available.",
            ),
            // ── F-2 用户登录 login/PAM（build-iso 装 login/PAM·加传统登录可选路径）──
            (
                "host.auth.login.policy",
                "Host Login/PAM Policy",
                CapabilityCategory::Configure,
                SafetyLevel::Guarded,
                true,
                "Controlled login/PAM policy management (optional traditional getty login path alongside the default conversational entry) with approval and audit. Dedicated executor pending.",
            ),
            // ── F-3 锁屏（gui 锁屏态·密码解锁）──
            (
                "host.session.lock",
                "Host Session Lock",
                CapabilityCategory::Actuate,
                SafetyLevel::Guarded,
                true,
                "Lock the GUI session (password unlock). Minimal hook into the self-rendered compositor lock state; dedicated unlock executor pending.",
            ),
            // ── F-4 生物识别 fprintd（build-iso 装·能力占位）──
            (
                "host.auth.biometric",
                "Host Biometric Auth (fprintd)",
                CapabilityCategory::Configure,
                SafetyLevel::Guarded,
                true,
                "Fingerprint enrollment/verify via fprintd. Capability placeholder: fprintd installed by build-iso; dedicated enroll/verify executor pending.",
            ),
            // ── F-5 用户级 services（systemd --user enable）──
            (
                "host.user.service.manage",
                "Host User-Level Service Manage",
                CapabilityCategory::Configure,
                SafetyLevel::Guarded,
                true,
                "Controlled per-user systemd --user service enable/disable with approval and audit. Dedicated executor pending.",
            ),
            // ── G-1 摄像头 v4l2（agent 拍照 / 录像能力）──
            (
                "device.camera.list",
                "Device Camera List (v4l2)",
                CapabilityCategory::Observe,
                SafetyLevel::Standard,
                false,
                "Read-only enumeration of v4l2 video capture devices (/dev/video*) with device metadata.",
            ),
            (
                "device.camera.capture",
                "Device Camera Capture (v4l2)",
                CapabilityCategory::Actuate,
                SafetyLevel::Guarded,
                true,
                "Capture a still photo / video clip from a v4l2 device with approval, offline-safe-state, and tamper-evident receipt. v4l2 installed by build-iso; dedicated capture executor pending.",
            ),
            // ── G-2 打印 CUPS（agent 打印能力）──
            (
                "device.printer.list",
                "Device Printer List (CUPS)",
                CapabilityCategory::Observe,
                SafetyLevel::Standard,
                false,
                "Read-only enumeration of CUPS printers and queue status (lpstat) with redacted evidence.",
            ),
            (
                "device.printer.print",
                "Device Printer Print (CUPS)",
                CapabilityCategory::Actuate,
                SafetyLevel::Guarded,
                true,
                "Submit a print job to a CUPS printer (lp) with approval, receipt, and audit. CUPS installed by build-iso; dedicated print executor pending.",
            ),
            // ── G-3 扫描 SANE（agent 扫描能力·配 Paperless 完整版）──
            (
                "device.scanner.list",
                "Device Scanner List (SANE)",
                CapabilityCategory::Observe,
                SafetyLevel::Standard,
                false,
                "Read-only enumeration of SANE scanner devices (scanimage -L) with device metadata.",
            ),
            (
                "device.scanner.scan",
                "Device Scanner Scan (SANE)",
                CapabilityCategory::Actuate,
                SafetyLevel::Guarded,
                true,
                "Scan a document via SANE (scanimage) and hand off to the local Paperless full edition with approval, receipt, and audit. SANE installed by build-iso; dedicated scan executor pending.",
            ),
        ];

        for (capability_id, name, category, safety_level, approval_required, description) in specs {
            // Actuate 类（拍照 / 打印 / 扫描 / 锁屏）需要离线安全态 + 防篡改 + 确定性日志（与 for_category 一致）；
            // Observe / Configure 类按 approval_required 收紧离线安全态即可。
            let actuate = matches!(category, CapabilityCategory::Actuate);
            self.register_capability(CapabilityDescriptor {
                capability_id: capability_id.to_string(),
                name: name.to_string(),
                capability_type: CapabilityType::Tool,
                version: "1.0.0".to_string(),
                description: description.to_string(),
                source_path: None,
                enabled: true,
                loaded_at: Some(Utc::now()),
                category,
                runtime_profile: RuntimeProfileMetadata::fleet_node_agent(),
                safety: CapabilitySafetyDeclaration {
                    action_class: ActionClass::LocalRuntime,
                    safety_level,
                    approval_required,
                    physical_interlock_required: false,
                    emergency_stop_required: false,
                    offline_safe_state_required: approval_required || actuate,
                    tamper_evidence_required: true,
                    deterministic_log_required: true,
                },
                resource_budget: Some(serde_json::json!({
                    "risk_level": if approval_required { "L2" } else { "L1" },
                    "free_shell_generalization": "forbidden",
                    "plaintext_secret_allowed": false,
                    // 诚实标记：能力已声明 + 底座（OS 包）由 build-iso 烤入可用，
                    // 但专用执行器（dedicated command）待补——agent 自知能力存在，专用面后续接。
                    "implementation_status": if actuate || approval_required {
                        "capability_declared_executor_pending"
                    } else {
                        "capability_available"
                    },
                })),
                transport: Some(serde_json::json!({
                    "event_topic": "command.dispatched",
                    "receipt_topic": "execution.receipted",
                    "audit_topic": "audit.evidence.created",
                })),
                binding: Some(CapabilityBinding {
                    capability_id: capability_id.to_string(),
                    // command_type=None：暂无专用 CommandType 变体，走通用 host shell-out 范式（最小钩子）；
                    // 后续补专用执行器时再绑定对应 CommandType（不破坏当前声明）。
                    handler_kind: "agentx.runtime.host_shell".to_string(),
                    command_type: None,
                    tool_id: None,
                    safety_aware: true,
                    registered_at: Utc::now(),
                }),
                evidence_requirements: if actuate || approval_required {
                    vec![
                        "plan".to_string(),
                        "policy_decision".to_string(),
                        "runtime_receipt".to_string(),
                        "audit_evidence".to_string(),
                    ]
                } else {
                    vec![
                        "policy_decision".to_string(),
                        "runtime_receipt".to_string(),
                        "audit_evidence".to_string(),
                    ]
                },
            })?;
        }

        Ok(())
    }

    pub fn load_memory_snapshot(
        &mut self,
        snapshot: MemorySnapshotRef,
    ) -> Result<(), CapabilityError> {
        self.snapshots.push(snapshot);
        self.save_snapshots()?;
        Ok(())
    }

    pub fn list_capabilities(&self) -> &[CapabilityDescriptor] {
        &self.capabilities
    }

    pub fn list_tools(&self) -> &[ToolRegistration] {
        &self.tools
    }

    pub fn list_snapshots(&self) -> &[MemorySnapshotRef] {
        &self.snapshots
    }

    pub fn list_skills(&self) -> &[agent_skill::SkillEntity] {
        &self.skills
    }

    pub fn generate_report(&self, agin: &str) -> CapabilityBootstrapReport {
        let skills = self
            .capabilities
            .iter()
            .filter(|c| c.capability_type == CapabilityType::Skill)
            .count() as u32;
        let knowledge = self
            .capabilities
            .iter()
            .filter(|c| c.capability_type == CapabilityType::Knowledge)
            .count() as u32;
        CapabilityBootstrapReport {
            agin: agin.to_string(),
            skills_loaded: skills,
            tools_registered: self.tools.len() as u32,
            knowledge_loaded: knowledge,
            memory_snapshots: self.snapshots.len() as u32,
            errors: Vec::new(),
            bootstrapped_at: Utc::now(),
        }
    }

    pub fn doctor(&self, agin: &str) -> CapabilityDoctorReport {
        let mut findings = Vec::new();
        for capability in &self.capabilities {
            if !capability.enabled {
                continue;
            }
            if matches!(
                capability.category,
                CapabilityCategory::Actuate
                    | CapabilityCategory::IndustrialControl
                    | CapabilityCategory::PhysicalControl
            ) && !capability
                .safety
                .is_complete_for_category(capability.category)
            {
                findings.push(format!(
                    "capability {} missing safety declaration for {:?}",
                    capability.capability_id, capability.category
                ));
            }
            if matches!(
                capability.category,
                CapabilityCategory::IndustrialControl | CapabilityCategory::PhysicalControl
            ) && capability
                .binding
                .as_ref()
                .map(|binding| !binding.safety_aware)
                .unwrap_or(true)
            {
                findings.push(format!(
                    "capability {} requires safety-aware handler binding",
                    capability.capability_id
                ));
            }
        }
        CapabilityDoctorReport {
            agin: agin.to_string(),
            status: if findings.is_empty() {
                CapabilityDoctorStatus::Passed
            } else {
                CapabilityDoctorStatus::Failed
            },
            findings,
            checked_at: Utc::now(),
        }
    }

    pub fn match_skills(
        &self,
        scenario: &str,
        available_tools: &[String],
        memory_refs: &[String],
    ) -> Vec<agent_skill::SkillEntity> {
        let mut store = agent_skill::SkillStore::new();
        for skill in &self.skills {
            store.create_skill(skill.clone());
        }
        let registry = agent_skill::SkillRegistry::new("agentx");
        let mut matches = registry.find_matching_skills(&store, scenario, available_tools);
        if !memory_refs.is_empty() {
            matches.sort_by(|left, right| {
                let left_bonus = left
                    .index
                    .trigger_keywords
                    .iter()
                    .filter(|keyword| memory_refs.iter().any(|item| item.contains(*keyword)))
                    .count();
                let right_bonus = right
                    .index
                    .trigger_keywords
                    .iter()
                    .filter(|keyword| memory_refs.iter().any(|item| item.contains(*keyword)))
                    .count();
                right_bonus.cmp(&left_bonus)
            });
        }
        matches
    }

    pub fn build_execution_plan(
        &self,
        request: &SkillRunRequest,
    ) -> Result<ExecutionPlan, CapabilityError> {
        let skill = self.resolve_skill(request)?;
        let mut steps = Vec::new();
        let mut capability_refs = Vec::new();
        for step in &skill.steps {
            let binding = self.binding_for_action(&step.action).ok_or_else(|| {
                CapabilityError::SkillExecutionFailed(format!(
                    "step {} action {} has no capability binding",
                    step.step_id, step.action
                ))
            })?;
            if !capability_refs.contains(&binding.capability_ref) {
                capability_refs.push(binding.capability_ref.clone());
            }
            steps.push(ExecutionPlanStep {
                step_id: step.step_id.clone(),
                action: step.action.clone(),
                capability_ref: binding.capability_ref,
                command_type: binding.command_type,
                safety: binding.safety,
            });
        }
        Ok(ExecutionPlan {
            plan_id: format!("plan-{}", uuid::Uuid::new_v4()),
            task_id: request.task_id.clone(),
            skill_id: skill.skill_id,
            steps,
            memory_refs: request.memory_refs.clone(),
            capability_refs,
        })
    }

    pub async fn run_skill(
        &mut self,
        request: SkillRunRequest,
    ) -> Result<SkillRunReceipt, CapabilityError> {
        let plan = self.build_execution_plan(&request)?;
        let mut status = ExecutionStatus::Completed;
        let mut executed_steps = Vec::new();
        let mut command_result_refs = Vec::new();
        let mut policy_decision_refs = Vec::new();
        let mut evidence_refs = vec!["runtime_receipt".to_string()];

        for step in &plan.steps {
            if step
                .safety
                .is_complete_for_category(category_for_action_class(step.safety.action_class))
            {
                let command_ref = format!("command_result:{}", step.step_id);
                let policy_ref = if step.capability_ref == "agentx.llm.configure" {
                    let policy_ref = format!(
                        "policy_decision:{}:allow_low_risk_with_receipt",
                        step.step_id
                    );
                    policy_decision_refs.push(policy_ref.clone());
                    if !evidence_refs.iter().any(|item| item == "policy_decision") {
                        evidence_refs.push("policy_decision".to_string());
                    }
                    Some(policy_ref)
                } else {
                    None
                };
                command_result_refs.push(command_ref.clone());
                executed_steps.push(ExecutionStepReceipt {
                    step_id: step.step_id.clone(),
                    capability_ref: step.capability_ref.clone(),
                    status: ExecutionStatus::Completed,
                    policy_decision_ref: policy_ref,
                    command_result_ref: Some(command_ref),
                    message: "step accepted by deterministic AgentX capability executor"
                        .to_string(),
                });
            } else {
                status = ExecutionStatus::Rejected;
                let policy_ref = format!("policy_decision:{}", step.step_id);
                policy_decision_refs.push(policy_ref.clone());
                executed_steps.push(ExecutionStepReceipt {
                    step_id: step.step_id.clone(),
                    capability_ref: step.capability_ref.clone(),
                    status: ExecutionStatus::Rejected,
                    policy_decision_ref: Some(policy_ref),
                    command_result_ref: None,
                    message: "step rejected by AgentX safety gate".to_string(),
                });
            }
        }

        if !policy_decision_refs.is_empty() {
            evidence_refs.push("policy_decision".to_string());
        }
        let procedural_memory_ref = if status == ExecutionStatus::Completed {
            Some(self.persist_procedural_memory(&request, &plan, &evidence_refs).await?)
        } else {
            None
        };

        self.update_skill_metrics(&plan.skill_id, status == ExecutionStatus::Completed);
        self.save_skills()?;

        Ok(SkillRunReceipt {
            receipt_id: format!("receipt-{}", uuid::Uuid::new_v4()),
            task_id: request.task_id,
            skill_id: plan.skill_id,
            status,
            executed_steps,
            memory_refs: plan.memory_refs,
            capability_refs: plan.capability_refs,
            command_result_refs,
            policy_decision_refs,
            evidence_refs,
            procedural_memory_ref,
            generated_at: Utc::now(),
        })
    }

    fn resolve_skill(
        &self,
        request: &SkillRunRequest,
    ) -> Result<agent_skill::SkillEntity, CapabilityError> {
        if let Some(skill_id) = &request.skill_id {
            return self
                .skills
                .iter()
                .find(|skill| &skill.skill_id == skill_id)
                .cloned()
                .ok_or_else(|| CapabilityError::SkillNotFound(skill_id.clone()));
        }
        self.match_skills(
            &request.scenario,
            &request.available_tools,
            &request.memory_refs,
        )
        .into_iter()
        .next()
        .ok_or_else(|| CapabilityError::SkillNotFound(request.scenario.clone()))
    }

    fn update_skill_metrics(&mut self, skill_id: &str, success: bool) {
        if let Some(skill) = self
            .skills
            .iter_mut()
            .find(|skill| skill.skill_id == skill_id)
        {
            skill.metrics.usage_count += 1;
            skill.metrics.total_executions += 1;
            if !success {
                skill.metrics.total_failures += 1;
            }
            skill.metrics.last_used_at = Utc::now();
            skill.metrics.success_rate = if skill.metrics.total_executions > 0 {
                (skill.metrics.total_executions - skill.metrics.total_failures) as f64
                    / skill.metrics.total_executions as f64
            } else {
                0.0
            };
            skill.metadata.updated_at = Utc::now();
        }
    }

    async fn persist_procedural_memory(
        &self,
        request: &SkillRunRequest,
        plan: &ExecutionPlan,
        evidence_refs: &[String],
    ) -> Result<String, CapabilityError> {
        let memory_path = self
            .storage_path
            .parent()
            .map(|path| path.join("memory"))
            .unwrap_or_else(|| self.storage_path.join("memory"));
        let mut memory = MemoryManager::new(memory_path);
        let _ = memory.load_state();
        if memory.profile().is_none() {
            memory.init_profile(&request.agin);
        }
        let mut entry = MemoryEntry::new(
            MemoryType::Procedural,
            &format!("skill.{}.run", plan.skill_id),
            &format!(
                "executed skill {} for scenario {}",
                plan.skill_id, request.scenario
            ),
            "skill_executor",
        )
        .with_priority(MemoryPriority::High)
        .with_metadata("skill_id", &plan.skill_id)
        .with_metadata("evidence_refs", &evidence_refs.join(","));
        if let Some(task_id) = &request.task_id {
            entry = entry.with_metadata("task_id", task_id);
        }
        let memory_id = memory.store(entry).await.map_err(|error| {
            CapabilityError::SkillExecutionFailed(format!(
                "failed to persist procedural memory: {error}"
            ))
        })?;
        memory.save_state().map_err(|error| {
            CapabilityError::SkillExecutionFailed(format!(
                "failed to save procedural memory: {error}"
            ))
        })?;
        Ok(memory_id)
    }

    fn binding_for_action(&self, action: &str) -> Option<ResolvedCapabilityBinding> {
        if let Some(capability) = self
            .capabilities
            .iter()
            .find(|capability| capability.capability_id == action || capability.name == action)
        {
            return Some(ResolvedCapabilityBinding {
                capability_ref: capability.capability_id.clone(),
                category: capability.category,
                command_type: capability
                    .binding
                    .as_ref()
                    .and_then(|binding| binding.command_type),
                safety: capability.safety.clone(),
            });
        }

        if self.tools.iter().any(|tool| tool.tool_id == action) {
            return Some(ResolvedCapabilityBinding {
                capability_ref: action.to_string(),
                category: CapabilityCategory::Compute,
                command_type: None,
                safety: CapabilitySafetyDeclaration::observe(),
            });
        }

        match action {
            "diagnostic.health" | "server.observe" => Some(ResolvedCapabilityBinding {
                capability_ref: action.to_string(),
                category: CapabilityCategory::Observe,
                command_type: Some(CommandType::Diagnostic),
                safety: CapabilitySafetyDeclaration::observe(),
            }),
            "config.update" => Some(ResolvedCapabilityBinding {
                capability_ref: action.to_string(),
                category: CapabilityCategory::Configure,
                command_type: Some(CommandType::ConfigUpdate),
                safety: CapabilitySafetyDeclaration::observe(),
            }),
            "host.security.audit" => Some(ResolvedCapabilityBinding {
                capability_ref: action.to_string(),
                category: CapabilityCategory::Observe,
                command_type: Some(CommandType::HostSecurityAudit),
                safety: CapabilitySafetyDeclaration::observe(),
            }),
            "host.security.manage" => Some(ResolvedCapabilityBinding {
                capability_ref: action.to_string(),
                category: CapabilityCategory::Configure,
                command_type: Some(CommandType::HostSecurityManage),
                safety: CapabilitySafetyDeclaration {
                    action_class: ActionClass::LocalRuntime,
                    safety_level: SafetyLevel::Guarded,
                    approval_required: true,
                    physical_interlock_required: false,
                    emergency_stop_required: false,
                    offline_safe_state_required: true,
                    tamper_evidence_required: true,
                    deterministic_log_required: true,
                },
            }),
            "host.firewall.audit" => Some(ResolvedCapabilityBinding {
                capability_ref: action.to_string(),
                category: CapabilityCategory::Observe,
                command_type: Some(CommandType::HostFirewallAudit),
                safety: CapabilitySafetyDeclaration::observe(),
            }),
            "host.ssh.policy.check" => Some(ResolvedCapabilityBinding {
                capability_ref: action.to_string(),
                category: CapabilityCategory::Observe,
                command_type: Some(CommandType::HostSshPolicyCheck),
                safety: CapabilitySafetyDeclaration::observe(),
            }),
            "host.patch.policy.manage" => Some(ResolvedCapabilityBinding {
                capability_ref: action.to_string(),
                category: CapabilityCategory::Configure,
                command_type: Some(CommandType::HostPatchPolicyManage),
                safety: CapabilitySafetyDeclaration {
                    action_class: ActionClass::LocalRuntime,
                    safety_level: SafetyLevel::Guarded,
                    approval_required: true,
                    physical_interlock_required: false,
                    emergency_stop_required: false,
                    offline_safe_state_required: true,
                    tamper_evidence_required: true,
                    deterministic_log_required: true,
                },
            }),
            "industrial_control" => Some(ResolvedCapabilityBinding {
                capability_ref: action.to_string(),
                category: CapabilityCategory::IndustrialControl,
                command_type: Some(CommandType::IndustrialControl),
                safety: CapabilitySafetyDeclaration::observe(),
            }),
            "physical_control" => Some(ResolvedCapabilityBinding {
                capability_ref: action.to_string(),
                category: CapabilityCategory::PhysicalControl,
                command_type: Some(CommandType::PhysicalControl),
                safety: CapabilitySafetyDeclaration::observe(),
            }),
            _ => None,
        }
    }

    fn save_capabilities(&self) -> Result<(), CapabilityError> {
        std::fs::create_dir_all(&self.storage_path)?;
        let data = serde_json::to_string_pretty(&self.capabilities)?;
        std::fs::write(self.capabilities_path(), data)?;
        Ok(())
    }

    fn save_skills(&self) -> Result<(), CapabilityError> {
        std::fs::create_dir_all(&self.storage_path)?;
        let data = serde_json::to_string_pretty(&self.skills)?;
        std::fs::write(self.skills_path(), data)?;
        Ok(())
    }

    fn save_tools(&self) -> Result<(), CapabilityError> {
        std::fs::create_dir_all(&self.storage_path)?;
        let data = serde_json::to_string_pretty(&self.tools)?;
        std::fs::write(self.tools_path(), data)?;
        Ok(())
    }

    fn save_snapshots(&self) -> Result<(), CapabilityError> {
        std::fs::create_dir_all(&self.storage_path)?;
        let data = serde_json::to_string_pretty(&self.snapshots)?;
        std::fs::write(self.snapshots_path(), data)?;
        Ok(())
    }

    pub fn load_all(&mut self) -> Result<(), CapabilityError> {
        let cap_path = self.capabilities_path();
        if cap_path.exists() {
            let data = std::fs::read_to_string(&cap_path)?;
            self.capabilities = serde_json::from_str(&data)?;
        }
        let tools_path = self.tools_path();
        if tools_path.exists() {
            let data = std::fs::read_to_string(&tools_path)?;
            self.tools = serde_json::from_str(&data)?;
        }
        let snap_path = self.snapshots_path();
        if snap_path.exists() {
            let data = std::fs::read_to_string(&snap_path)?;
            self.snapshots = serde_json::from_str(&data)?;
        }
        let skills_path = self.skills_path();
        if skills_path.exists() {
            let data = std::fs::read_to_string(&skills_path)?;
            self.skills = serde_json::from_str(&data)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_skill::{
        SkillCategory, SkillEntity, SkillEvolution, SkillExtractionMethod, SkillIndex,
        SkillMetadata, SkillMetrics, SkillProvenance, SkillState, SkillStep,
    };

    fn active_skill(skill_id: &str, action: &str) -> SkillEntity {
        SkillEntity {
            skill_id: skill_id.to_string(),
            agent_id: "agin-test".to_string(),
            name: "diagnostic_skill".to_string(),
            description: "Run a low-risk diagnostic".to_string(),
            version: 1,
            category: SkillCategory::TaskExecution,
            steps: vec![SkillStep {
                step_id: "step-1".to_string(),
                order: 1,
                description: "observe host status".to_string(),
                action: action.to_string(),
                validation: "receipt exists".to_string(),
                fallback: None,
                estimated_time_ms: Some(10),
                critical: true,
            }],
            preconditions: vec![],
            postconditions: vec!["receipt written".to_string()],
            metrics: SkillMetrics {
                success_rate: 0.9,
                usage_count: 5,
                last_used_at: Utc::now(),
                avg_execution_time_ms: 10,
                total_executions: 5,
                total_failures: 0,
            },
            provenance: SkillProvenance {
                source_task_ids: vec!["task-seed".to_string()],
                extracted_at: Utc::now(),
                extraction_method: SkillExtractionMethod::Manual,
                parent_skill_id: None,
            },
            evolution: SkillEvolution {
                patch_history: vec![],
                current_version: 1,
                last_evolved_at: Utc::now(),
                evolution_score: 0.8,
            },
            state: SkillState::Active,
            index: SkillIndex {
                semantic_vector: None,
                trigger_keywords: vec!["diagnostic".to_string()],
                scenario_patterns: vec!["host status".to_string()],
            },
            metadata: SkillMetadata {
                created_at: Utc::now(),
                updated_at: Utc::now(),
                created_by: "test".to_string(),
                tags: vec!["diagnostic".to_string()],
            },
        }
    }

    fn write_skill(path: &std::path::Path, skill: &SkillEntity) {
        std::fs::write(path, serde_json::to_string_pretty(skill).unwrap()).unwrap();
    }

    #[test]
    fn test_skill_load() {
        let dir = tempfile::tempdir().unwrap();
        let skill_path = dir.path().join("test-skill.json");
        write_skill(&skill_path, &active_skill("skill-1", "diagnostic.health"));

        let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
        let result = bootstrap
            .load_skill(SkillLoadRequest {
                skill_id: "skill-1".to_string(),
                skill_name: "Test Skill".to_string(),
                source_path: skill_path.to_string_lossy().to_string(),
                config: None,
            })
            .unwrap();
        assert!(result.success);
        assert_eq!(result.skill_id, "skill-1");
    }

    #[test]
    fn test_skill_load_rejects_invalid_direct_hardware_action_without_capability_binding() {
        let dir = tempfile::tempdir().unwrap();
        let skill_path = dir.path().join("unsafe-skill.json");
        write_skill(
            &skill_path,
            &active_skill("skill-unsafe", "industrial_control"),
        );

        let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
        let error = bootstrap
            .load_skill(SkillLoadRequest {
                skill_id: "skill-unsafe".to_string(),
                skill_name: "Unsafe Skill".to_string(),
                source_path: skill_path.to_string_lossy().to_string(),
                config: None,
            })
            .unwrap_err();

        assert!(error.to_string().contains("safety-aware capability"));
    }

    #[tokio::test]
    async fn test_skill_run_generates_execution_receipt_and_procedural_memory() {
        let dir = tempfile::tempdir().unwrap();
        let skill_path = dir.path().join("test-skill.json");
        write_skill(&skill_path, &active_skill("skill-1", "diagnostic.health"));

        let mut bootstrap = CapabilityBootstrap::new(dir.path().join("capability"));
        bootstrap
            .load_skill(SkillLoadRequest {
                skill_id: "skill-1".to_string(),
                skill_name: "Test Skill".to_string(),
                source_path: skill_path.to_string_lossy().to_string(),
                config: None,
            })
            .unwrap();

        let receipt = bootstrap
            .run_skill(SkillRunRequest {
                skill_id: Some("skill-1".to_string()),
                task_id: Some("task-1".to_string()),
                agin: "agin-test".to_string(),
                scenario: "host status diagnostic".to_string(),
                context: serde_json::json!({"requestId": "req-1"}),
                memory_refs: vec!["mem-1".to_string()],
                available_tools: vec!["diagnostic.health".to_string()],
            })
            .await
            .unwrap();

        assert_eq!(receipt.status, ExecutionStatus::Completed);
        assert_eq!(receipt.skill_id, "skill-1");
        assert_eq!(receipt.memory_refs, vec!["mem-1"]);
        assert_eq!(receipt.executed_steps.len(), 1);
        assert_eq!(
            receipt.executed_steps[0].capability_ref,
            "diagnostic.health"
        );
        assert!(receipt.procedural_memory_ref.is_some());
        assert!(receipt
            .evidence_refs
            .iter()
            .any(|item| item == "runtime_receipt"));
    }

    #[tokio::test]
    async fn test_agentx_llm_configure_is_formal_controlled_capability() {
        let dir = tempfile::tempdir().unwrap();
        let skill_path = dir.path().join("agentx-llm-configure.json");
        write_skill(
            &skill_path,
            &active_skill("skill-agentx-llm-configure", "agentx.llm.configure"),
        );

        let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
        bootstrap
            .register_agentx_llm_configure_capability()
            .expect("AgentX model config capability should register");

        let descriptor = bootstrap
            .list_capabilities()
            .iter()
            .find(|capability| capability.capability_id == "agentx.llm.configure")
            .expect("agentx.llm.configure should be present in capability registry");
        assert_eq!(descriptor.category, CapabilityCategory::Configure);
        assert!(descriptor.safety.deterministic_log_required);
        assert_eq!(
            descriptor
                .binding
                .as_ref()
                .and_then(|binding| binding.command_type),
            Some(CommandType::AgentXLlmConfigure)
        );
        assert!(descriptor
            .evidence_requirements
            .contains(&"policy_decision".to_string()));
        assert!(descriptor
            .evidence_requirements
            .contains(&"runtime_receipt".to_string()));

        bootstrap
            .load_skill(SkillLoadRequest {
                skill_id: "skill-agentx-llm-configure".to_string(),
                skill_name: "AgentX LLM Configure".to_string(),
                source_path: skill_path.to_string_lossy().to_string(),
                config: None,
            })
            .expect("skill should load through formal capability binding");

        let receipt = bootstrap
            .run_skill(SkillRunRequest {
                skill_id: Some("skill-agentx-llm-configure".to_string()),
                task_id: Some("task-agentx-llm-configure".to_string()),
                agin: "agin-test".to_string(),
                scenario: "configure AgentX model provider".to_string(),
                context: serde_json::json!({
                    "provider_id": "minimax_anthropic_compatible",
                    "model": "MiniMax-2.7",
                    "credential_ref": "enterprise-os://org_test/controlled-secrets/secret_test"
                }),
                memory_refs: vec![],
                available_tools: vec![],
            })
            .await
            .expect("controlled capability should produce an execution receipt");

        assert_eq!(receipt.status, ExecutionStatus::Completed);
        assert_eq!(receipt.capability_refs, vec!["agentx.llm.configure"]);
        assert!(receipt
            .policy_decision_refs
            .iter()
            .any(|item| item.contains("allow_low_risk_with_receipt")));
        assert!(receipt
            .evidence_refs
            .contains(&"policy_decision".to_string()));
        assert!(receipt
            .evidence_refs
            .contains(&"runtime_receipt".to_string()));
    }

    #[test]
    fn test_agentx_llm_complete_is_formal_controlled_capability() {
        let dir = tempfile::tempdir().unwrap();
        let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
        bootstrap
            .register_agentx_llm_complete_capability()
            .expect("AgentX LLM completion capability should register");

        let descriptor = bootstrap
            .list_capabilities()
            .iter()
            .find(|capability| capability.capability_id == "agentx.llm.complete")
            .expect("agentx.llm.complete should be present in capability registry");
        assert_eq!(descriptor.category, CapabilityCategory::Compute);
        assert!(descriptor.safety.deterministic_log_required);
        assert_eq!(
            descriptor
                .binding
                .as_ref()
                .and_then(|binding| binding.command_type),
            Some(CommandType::AgentXLlmComplete)
        );
        assert!(descriptor
            .evidence_requirements
            .contains(&"policy_decision".to_string()));
        assert!(descriptor
            .evidence_requirements
            .contains(&"execution_receipt".to_string()));
    }

    #[test]
    fn test_host_governance_capabilities_are_formal_controlled_capabilities() {
        let dir = tempfile::tempdir().unwrap();
        let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
        bootstrap
            .register_host_governance_capabilities()
            .expect("host governance capabilities should register");

        let expectations = [
            (
                "host.security.audit",
                CommandType::HostSecurityAudit,
                CapabilityCategory::Observe,
                false,
            ),
            (
                "host.security.manage",
                CommandType::HostSecurityManage,
                CapabilityCategory::Configure,
                true,
            ),
            (
                "host.firewall.audit",
                CommandType::HostFirewallAudit,
                CapabilityCategory::Observe,
                false,
            ),
            (
                "host.ssh.policy.check",
                CommandType::HostSshPolicyCheck,
                CapabilityCategory::Observe,
                false,
            ),
            (
                "host.patch.policy.manage",
                CommandType::HostPatchPolicyManage,
                CapabilityCategory::Configure,
                true,
            ),
        ];

        for (capability_id, command_type, category, approval_required) in expectations {
            let descriptor = bootstrap
                .list_capabilities()
                .iter()
                .find(|capability| capability.capability_id == capability_id)
                .expect("host governance capability should be present");
            assert_eq!(descriptor.category, category);
            assert_eq!(descriptor.safety.approval_required, approval_required);
            assert!(descriptor.safety.deterministic_log_required);
            assert!(descriptor.safety.tamper_evidence_required);
            assert_eq!(
                descriptor
                    .binding
                    .as_ref()
                    .and_then(|binding| binding.command_type),
                Some(command_type)
            );
            assert!(descriptor
                .evidence_requirements
                .contains(&"policy_decision".to_string()));
            assert!(descriptor
                .evidence_requirements
                .contains(&"applied_diff".to_string()));
            assert!(descriptor
                .evidence_requirements
                .contains(&"rollback_hint".to_string()));
            assert!(descriptor
                .resource_budget
                .as_ref()
                .is_some_and(|value| value["free_shell_generalization"] == "forbidden"));
        }
    }

    #[test]
    fn test_software_ecosystem_capabilities_register_and_pass_doctor() {
        let dir = tempfile::tempdir().unwrap();
        let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
        bootstrap
            .register_software_ecosystem_capabilities()
            .expect("software ecosystem capabilities should register");

        // (capability_id, 期望 category, 期望 approval_required)
        let expectations = [
            ("software.flatpak.list", CapabilityCategory::Observe, false),
            ("software.flatpak.install", CapabilityCategory::Actuate, true),
            ("software.app.list", CapabilityCategory::Observe, false),
            ("software.app.launch", CapabilityCategory::Actuate, true),
            ("network.hotspot.status", CapabilityCategory::Observe, false),
            (
                "network.hotspot.configure",
                CapabilityCategory::Configure,
                true,
            ),
            ("network.share.list", CapabilityCategory::Observe, false),
            ("network.share.mount", CapabilityCategory::Actuate, true),
        ];

        for (capability_id, category, approval_required) in expectations {
            let descriptor = bootstrap
                .list_capabilities()
                .iter()
                .find(|capability| capability.capability_id == capability_id)
                .expect("software ecosystem capability should be present");
            assert_eq!(descriptor.category, category, "{capability_id} category");
            assert_eq!(
                descriptor.safety.approval_required, approval_required,
                "{capability_id} approval_required"
            );
            // 执行类必须满足其 category 的安全完整性门（否则 doctor 会 flag）。
            assert!(
                descriptor.safety.is_complete_for_category(category),
                "{capability_id} safety incomplete for {category:?}"
            );
            assert!(descriptor
                .resource_budget
                .as_ref()
                .is_some_and(|value| value["free_shell_generalization"] == "forbidden"));
            // 不引入新 CommandType（不动 agentx-soul 枚举）。
            assert!(descriptor
                .binding
                .as_ref()
                .and_then(|binding| binding.command_type)
                .is_none());
        }

        // 所有能力（含 Actuate）安全声明完整 → doctor 通过。
        let report = bootstrap.doctor("agin-test");
        assert_eq!(report.status, CapabilityDoctorStatus::Passed, "{:?}", report.findings);
    }

    #[test]
    fn test_device_and_user_capabilities_register_with_honest_safety_and_status() {
        let dir = tempfile::tempdir().unwrap();
        let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
        bootstrap
            .register_device_and_user_capabilities()
            .expect("device/user capabilities should register");

        // (capability_id, category, approval_required)
        let expectations = [
            ("host.user.list", CapabilityCategory::Observe, false),
            ("host.user.manage", CapabilityCategory::Configure, true),
            ("host.auth.login.policy", CapabilityCategory::Configure, true),
            ("host.session.lock", CapabilityCategory::Actuate, true),
            ("host.auth.biometric", CapabilityCategory::Configure, true),
            (
                "host.user.service.manage",
                CapabilityCategory::Configure,
                true,
            ),
            ("device.camera.list", CapabilityCategory::Observe, false),
            ("device.camera.capture", CapabilityCategory::Actuate, true),
            ("device.printer.list", CapabilityCategory::Observe, false),
            ("device.printer.print", CapabilityCategory::Actuate, true),
            ("device.scanner.list", CapabilityCategory::Observe, false),
            ("device.scanner.scan", CapabilityCategory::Actuate, true),
        ];

        for (capability_id, category, approval_required) in expectations {
            let descriptor = bootstrap
                .list_capabilities()
                .iter()
                .find(|capability| capability.capability_id == capability_id)
                .expect("device/user capability should be present");
            assert_eq!(descriptor.category, category, "{capability_id} category");
            assert_eq!(
                descriptor.safety.approval_required, approval_required,
                "{capability_id} approval_required"
            );
            // 全部能力都要求可审计（防篡改 + 确定性日志），与 host governance 同款。
            assert!(descriptor.safety.tamper_evidence_required);
            assert!(descriptor.safety.deterministic_log_required);
            // 暂无专用 CommandType 绑定（走通用 host_shell 范式·诚实标 executor pending）。
            assert_eq!(
                descriptor
                    .binding
                    .as_ref()
                    .and_then(|binding| binding.command_type),
                None,
                "{capability_id} should have no dedicated command_type yet"
            );
            assert_eq!(
                descriptor
                    .binding
                    .as_ref()
                    .map(|binding| binding.handler_kind.as_str()),
                Some("agentx.runtime.host_shell")
            );
            // 禁止自由 shell 泛化。
            assert!(descriptor
                .resource_budget
                .as_ref()
                .is_some_and(|value| value["free_shell_generalization"] == "forbidden"));
            // Actuate / 需审批类必须诚实标 executor_pending；纯只读标 capability_available。
            let status = descriptor.resource_budget.as_ref().unwrap()["implementation_status"]
                .as_str()
                .unwrap()
                .to_string();
            if matches!(category, CapabilityCategory::Actuate) || approval_required {
                assert_eq!(status, "capability_declared_executor_pending");
                assert!(descriptor.safety.offline_safe_state_required);
            } else {
                assert_eq!(status, "capability_available");
            }
        }
    }

    #[test]
    fn test_capability_doctor_flags_non_observe_capability_without_safety_declaration() {
        let dir = tempfile::tempdir().unwrap();
        let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
        bootstrap
            .register_capability(CapabilityDescriptor {
                capability_id: "cap-actuate".to_string(),
                name: "Actuate".to_string(),
                capability_type: CapabilityType::Tool,
                version: "1.0.0".to_string(),
                description: "unsafe actuator".to_string(),
                source_path: None,
                enabled: true,
                loaded_at: Some(Utc::now()),
                category: CapabilityCategory::Actuate,
                runtime_profile: crate::manifest::RuntimeProfileMetadata::l3_full_agent_runtime(),
                safety: CapabilitySafetyDeclaration::default(),
                resource_budget: None,
                transport: None,
                binding: None,
                evidence_requirements: vec![],
            })
            .unwrap();

        let report = bootstrap.doctor("agin-test");
        assert_eq!(report.status, CapabilityDoctorStatus::Failed);
        assert!(report
            .findings
            .iter()
            .any(|finding| finding.contains("missing safety declaration")));
    }

    #[test]
    fn test_tool_registration() {
        let dir = tempfile::tempdir().unwrap();
        let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
        bootstrap
            .register_tool(ToolRegistration {
                tool_id: "tool-1".to_string(),
                tool_name: "Test Tool".to_string(),
                tool_type: "http".to_string(),
                endpoint: Some("http://localhost:8080".to_string()),
                config: None,
                registered_at: Utc::now(),
            })
            .unwrap();
        assert_eq!(bootstrap.list_tools().len(), 1);
    }

    #[test]
    fn test_memory_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
        bootstrap
            .load_memory_snapshot(MemorySnapshotRef {
                snapshot_id: "snap-1".to_string(),
                created_at: Utc::now(),
                size_bytes: 1024,
                checksum: "abc123".to_string(),
                description: "Test snapshot".to_string(),
            })
            .unwrap();
        assert_eq!(bootstrap.list_snapshots().len(), 1);
    }

    #[test]
    fn test_capability_report() {
        let dir = tempfile::tempdir().unwrap();
        let skill_path = dir.path().join("test-skill.json");
        write_skill(&skill_path, &active_skill("skill-1", "diagnostic.health"));

        let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
        bootstrap
            .load_skill(SkillLoadRequest {
                skill_id: "skill-1".to_string(),
                skill_name: "Test Skill".to_string(),
                source_path: skill_path.to_string_lossy().to_string(),
                config: None,
            })
            .unwrap();
        let report = bootstrap.generate_report("agin-test");
        assert_eq!(report.skills_loaded, 1);
        assert_eq!(report.agin, "agin-test");
    }

    #[test]
    fn test_persistence_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let skill_path = dir.path().join("test-skill.json");
        write_skill(&skill_path, &active_skill("skill-1", "diagnostic.health"));

        {
            let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
            bootstrap
                .load_skill(SkillLoadRequest {
                    skill_id: "skill-1".to_string(),
                    skill_name: "Test Skill".to_string(),
                    source_path: skill_path.to_string_lossy().to_string(),
                    config: None,
                })
                .unwrap();
        }

        let mut bootstrap2 = CapabilityBootstrap::new(dir.path().to_path_buf());
        bootstrap2.load_all().unwrap();
        assert_eq!(bootstrap2.list_capabilities().len(), 1);
    }
}
