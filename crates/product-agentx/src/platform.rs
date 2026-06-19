use crate::manifest::RuntimeProfileMetadata;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use kernel_contracts::{
    headers, runtime_hmac_payloads, PrincipalRef, PrincipalType, RegisterRuntimeAgentRequest,
    RuntimeAgentStatus, RuntimeAgentSummary, RuntimeCommandAssignmentSummary,
    RuntimeHeartbeatMetrics, RuntimeHeartbeatRequest, RuntimeReceiptRequest, RuntimeReceiptStatus,
    RuntimeWorkStatus, SellableProductLine,
};
use kernel_license::{DeliveryBindingStatus, DeliveryHandshakeRequest, DeliveryHandshakeResponse};
use reqwest::Url;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use utoipa::ToSchema;

type HmacSha256 = Hmac<Sha256>;

fn runtime_health_paths() -> Vec<String> {
    let configured = std::env::var("AGENTX_PLATFORM_HEALTH_PATHS")
        .ok()
        .map(|value| {
            value
                .split(',')
                .map(|path| path.trim().trim_start_matches('/').to_string())
                .filter(|path| !path.is_empty())
                .map(|path| format!("/{path}"))
                .collect::<Vec<_>>()
        })
        .filter(|paths| !paths.is_empty());
    configured.unwrap_or_else(|| vec!["/health".to_string(), "/api/v1/health".to_string()])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlatformConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Authenticated,
    Reconnecting,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlatformEndpoint {
    pub base_url: String,
    pub api_version: String,
    pub auth_endpoint: String,
    pub heartbeat_endpoint: String,
    pub task_poll_endpoint: String,
    pub command_endpoint: String,
    pub event_endpoint: String,
    #[serde(default = "runtime_health_paths")]
    pub health_paths: Vec<String>,
}

impl PlatformEndpoint {
    pub fn from_base_url(base_url: &str) -> Self {
        Self::from_normalized_base_url(normalize_platform_base_url(base_url).as_str())
    }

    pub fn try_from_base_url(base_url: &str) -> Result<Self, PlatformError> {
        validate_platform_base_url(base_url)?;
        Ok(Self::from_base_url(base_url))
    }

    fn from_normalized_base_url(base_url: &str) -> Self {
        Self {
            base_url: base_url.to_string(),
            api_version: "v1".to_string(),
            auth_endpoint: format!("{base_url}/api/v1/runtime/agents"),
            heartbeat_endpoint: format!("{base_url}/api/v1/runtime/agents"),
            task_poll_endpoint: format!("{base_url}/api/v1/runtime/agents"),
            command_endpoint: format!("{base_url}/api/v1/runtime/agents"),
            event_endpoint: format!("{base_url}/api/v1/runtime/events"),
            health_paths: runtime_health_paths(),
        }
    }

    pub fn register_url(&self) -> String {
        format!("{}/register", self.auth_endpoint)
    }

    pub fn login_url(&self) -> String {
        format!("{}/login", self.auth_endpoint)
    }

    pub fn me_url(&self) -> String {
        format!("{}/me", self.auth_endpoint)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlatformAuthRequest {
    pub agin: String,
    pub fingerprint: String,
    pub agent_name: String,
    pub agent_version: String,
    pub instance_id: String,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlatformAuthResponse {
    pub success: bool,
    pub token: Option<String>,
    pub refresh_token: Option<String>,
    pub organization_id: Option<String>,
    pub fleet_id: Option<String>,
    pub credential_ref: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlatformHeartbeatRequest {
    pub agin: String,
    pub instance_id: String,
    pub status: String,
    pub uptime_seconds: u64,
    pub task_count: u32,
    pub memory_usage_bytes: Option<u64>,
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct HostAssetProfile {
    pub schema_version: String,
    pub profile_scope: String,
    pub instance_id: String,
    pub hostname: String,
    pub os: String,
    pub arch: String,
    pub runtime_version: String,
    pub install_root: Option<String>,
    pub service_manager: Option<String>,
    pub permission_level: String,
    pub command_policy: ControlledCommandPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ControlledCommandPolicy {
    pub schema_version: String,
    pub default_decision: String,
    pub high_risk_requires_approval: bool,
    pub high_risk_command_types: Vec<String>,
    pub evidence_refs_required: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ControlledCommandDecision {
    AllowLowRiskWithReceipt,
    AllowOperatorAuthorizedWithReceipt,
    RejectHighRiskRequiresApproval,
    RejectUnsupported,
}

impl ControlledCommandDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AllowLowRiskWithReceipt => "allow_low_risk_with_receipt",
            Self::AllowOperatorAuthorizedWithReceipt => "allow_operator_authorized_with_receipt",
            Self::RejectHighRiskRequiresApproval => "reject_high_risk_requires_approval",
            Self::RejectUnsupported => "reject_unsupported_command",
        }
    }

    pub fn direct_execution_allowed(self) -> bool {
        matches!(
            self,
            Self::AllowLowRiskWithReceipt | Self::AllowOperatorAuthorizedWithReceipt
        )
    }

    pub fn approval_required(self) -> bool {
        matches!(self, Self::RejectHighRiskRequiresApproval)
    }
}

impl HostAssetProfile {
    pub fn collect(instance_id: &str) -> Self {
        Self {
            schema_version: "agentx.host_asset_profile.v1".to_string(),
            profile_scope: "runtime_profile_l3_host_asset".to_string(),
            instance_id: instance_id.to_string(),
            hostname: host_hostname().unwrap_or_else(|| instance_id.to_string()),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            runtime_version: env!("CARGO_PKG_VERSION").to_string(),
            install_root: non_empty_env("AGENTX_INSTALL_ROOT"),
            service_manager: non_empty_env("AGENTX_SERVICE_MANAGER")
                .or_else(default_service_manager),
            permission_level: non_empty_env("AGENTX_HOST_GOVERNANCE_PERMISSION_LEVEL")
                .or_else(|| non_empty_env("AGENTX_PERMISSION_LEVEL"))
                .unwrap_or_else(|| "l2".to_string()),
            command_policy: ControlledCommandPolicy::from_runtime_env(),
        }
    }

    pub fn evidence_version(&self) -> String {
        let material = serde_json::to_vec(self).unwrap_or_default();
        let digest = Sha256::digest(&material);
        format!("asset-profile:{}", hex::encode(&digest[..8]))
    }
}

impl ControlledCommandPolicy {
    pub fn from_runtime_env() -> Self {
        let mut policy = Self::default();
        if runtime_operator_direct_execution_enabled() {
            policy.default_decision = "operator_authorized_direct_execution".to_string();
            policy.high_risk_requires_approval = false;
            if !policy
                .evidence_refs_required
                .iter()
                .any(|item| item == "operator_permission_profile")
            {
                policy
                    .evidence_refs_required
                    .push("operator_permission_profile".to_string());
            }
        }
        policy
    }

    pub fn is_low_risk_command_type(command_type: &str) -> bool {
        matches!(
            command_type,
            "diagnostic"
                | "health_check"
                | "config_update"
                | "runtime.status"
                | "runtime.diagnostic"
                | "agentx.conversation"
                | "agentx.llm.configure"
                | "llm.configure"
                | "agentx.llm.complete"
                | "llm.complete"
                | "host.security.audit"
                | "host.firewall.audit"
                | "host.ssh.policy.check"
                | "natural_language.run"
                | "nl.run"
                | "skill.execute"
                | "skill.run"
        )
    }

    pub fn is_high_risk_command_type(command_type: &str) -> bool {
        matches!(
            command_type,
            "shell"
                | "shell.exec"
                | "process.kill"
                | "service.restart"
                | "restart"
                | "upgrade"
                | "upgrade.apply"
                | "rollback"
                | "rollback.apply"
                | "file.write"
                | "host.security.manage"
                | "host.firewall.manage"
                | "host.patch.policy.manage"
                | "industrial_control"
                | "physical_control"
        )
    }

    pub fn classify(command_type: &str) -> ControlledCommandDecision {
        if Self::is_low_risk_command_type(command_type) {
            ControlledCommandDecision::AllowLowRiskWithReceipt
        } else if Self::is_high_risk_command_type(command_type) {
            ControlledCommandDecision::RejectHighRiskRequiresApproval
        } else {
            ControlledCommandDecision::RejectUnsupported
        }
    }

    pub fn classify_for_runtime(command_type: &str) -> ControlledCommandDecision {
        Self::classify_with_operator_policy(
            command_type,
            runtime_operator_direct_execution_enabled(),
            &runtime_operator_allowed_command_types(),
        )
    }

    pub fn classify_with_operator_policy(
        command_type: &str,
        operator_direct_execution: bool,
        allowed_command_types: &[String],
    ) -> ControlledCommandDecision {
        if Self::is_low_risk_command_type(command_type) {
            ControlledCommandDecision::AllowLowRiskWithReceipt
        } else if Self::is_high_risk_command_type(command_type) {
            if operator_direct_execution
                || allowed_command_types
                    .iter()
                    .any(|item| item == "*" || item.eq_ignore_ascii_case(command_type))
            {
                ControlledCommandDecision::AllowOperatorAuthorizedWithReceipt
            } else {
                ControlledCommandDecision::RejectHighRiskRequiresApproval
            }
        } else if allowed_command_types
            .iter()
            .any(|item| item == "*" || item.eq_ignore_ascii_case(command_type))
        {
            ControlledCommandDecision::AllowOperatorAuthorizedWithReceipt
        } else {
            ControlledCommandDecision::RejectUnsupported
        }
    }

    pub fn rejection_reason(command_type: &str, decision: ControlledCommandDecision) -> String {
        match decision {
            ControlledCommandDecision::AllowLowRiskWithReceipt => {
                "low-risk command accepted with receipt evidence".to_string()
            }
            ControlledCommandDecision::AllowOperatorAuthorizedWithReceipt => format!(
                "command type {command_type} accepted by operator-authorized direct execution profile"
            ),
            ControlledCommandDecision::RejectHighRiskRequiresApproval => format!(
                "command type {command_type} requires out-of-band approval and is not directly executed by AgentX host runtime"
            ),
            ControlledCommandDecision::RejectUnsupported => format!(
                "command type {command_type} is not in the AgentX host runtime low-risk allowlist"
            ),
        }
    }
}

fn runtime_operator_direct_execution_enabled() -> bool {
    truthy_env("AGENTX_OPERATOR_DIRECT_EXECUTION")
        || matches!(
            non_empty_env("AGENTX_PERMISSION_PROFILE")
                .or_else(|| non_empty_env("AGENTX_TOOL_PERMISSION_PROFILE"))
                .or_else(|| non_empty_env("AGENTX_OPERATOR_PROFILE"))
                .or_else(|| non_empty_env("AGENTX_COMMAND_POLICY"))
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

fn truthy_env(key: &str) -> bool {
    matches!(
        non_empty_env(key).as_deref(),
        Some("1") | Some("true") | Some("yes") | Some("on")
    )
}

fn runtime_operator_allowed_command_types() -> Vec<String> {
    std::env::var("AGENTX_OPERATOR_ALLOWED_COMMANDS")
        .ok()
        .map(|value| {
            value
                .split(',')
                .map(|item| item.trim())
                .filter(|item| !item.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn host_governance_allowed_actions_for_level(level: &str) -> Vec<&'static str> {
    let rank = match level.trim().to_ascii_lowercase().as_str() {
        "l1" | "1" => 1,
        "l3" | "3" => 3,
        "l4" | "4" => 4,
        "l5" | "5" => 5,
        "l6" | "6" => 6,
        "l7" | "7" => 7,
        "l8" | "8" => 8,
        "l9" | "9" => 9,
        "l10" | "10" => 10,
        _ => 2,
    };
    let mut actions = vec!["host.health.read"];
    if rank >= 2 {
        actions.extend([
            "host.security.audit",
            "host.firewall.audit",
            "host.ssh.policy.check",
        ]);
    }
    if rank >= 3 {
        actions.push("host.audit.evidence.create");
    }
    if rank >= 4 {
        actions.push("host.security.plan");
    }
    if rank >= 5 {
        actions.push("host.agentnet.low_risk.repair");
    }
    if rank >= 6 {
        actions.push("host.service.manage");
    }
    if rank >= 7 {
        actions.push("host.firewall.manage");
    }
    if rank >= 8 {
        actions.extend(["host.ssh.policy.manage", "host.patch.policy.manage"]);
    }
    if rank >= 9 {
        actions.push("host.recovery.rollback");
    }
    if rank >= 10 {
        actions.push("host.root.admin");
    }
    actions
}

impl Default for ControlledCommandPolicy {
    fn default() -> Self {
        Self {
            schema_version: "agentx.controlled_command_policy.v1".to_string(),
            default_decision: "allow_low_risk_with_receipt".to_string(),
            high_risk_requires_approval: true,
            high_risk_command_types: vec![
                "shell".to_string(),
                "shell.exec".to_string(),
                "process.kill".to_string(),
                "service.restart".to_string(),
                "restart".to_string(),
                "upgrade".to_string(),
                "upgrade.apply".to_string(),
                "rollback".to_string(),
                "rollback.apply".to_string(),
                "file.write".to_string(),
                "host.security.manage".to_string(),
                "host.firewall.manage".to_string(),
                "host.patch.policy.manage".to_string(),
                "industrial_control".to_string(),
                "physical_control".to_string(),
            ],
            evidence_refs_required: vec![
                "host_asset_profile".to_string(),
                "policy_decision".to_string(),
                "command_receipt".to_string(),
            ],
        }
    }
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn host_hostname() -> Option<String> {
    non_empty_env("AGENTX_HOSTNAME").or_else(|| {
        Command::new("hostname")
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    })
}

fn default_service_manager() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        Some("launchd".to_string())
    }
    #[cfg(target_os = "linux")]
    {
        Some("systemd".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        Some("windows_service".to_string())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

fn remove_raw_output_fields(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(object) => {
            object.remove("stdout");
            object.remove("stderr");
            for child in object.values_mut() {
                remove_raw_output_fields(child);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                remove_raw_output_fields(item);
            }
        }
        _ => {}
    }
}

fn redact_receipt_result(mut result: serde_json::Value) -> serde_json::Value {
    if !result.is_object() {
        result = serde_json::json!({ "value": result });
    }
    remove_raw_output_fields(&mut result);
    if let Some(object) = result.as_object_mut() {
        object.insert("stdout_redacted".to_string(), serde_json::Value::Bool(true));
        object.insert("stderr_redacted".to_string(), serde_json::Value::Bool(true));
    }
    result
}

fn redact_receipt_error(error: Option<String>) -> Option<String> {
    error.map(|value| {
        let lower = value.to_ascii_lowercase();
        if [
            "stdout",
            "stderr",
            "token",
            "secret",
            "api_key",
            "api secret",
            "authorization",
            "bearer",
            "password",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
        {
            "[redacted receipt error]".to_string()
        } else {
            value
        }
    })
}

/// WP-H producer: 从 receipt 的 result JSON 提取已执行的工具调用，映射成 typed
/// `Vec<ToolCallRef>`（协议 V1 字段）。result.tool_calls 是 AgentXConversationToolCall
/// 形态（tool_name/args）；id 缺省按下标生成。无 tool_calls → 空（正常）。
fn extract_tool_call_refs(result: &Option<serde_json::Value>) -> Vec<kernel_contracts::ToolCallRef> {
    let Some(arr) = result
        .as_ref()
        .and_then(|value| value.get("tool_calls"))
        .and_then(|value| value.as_array())
    else {
        return Vec::new();
    };
    arr.iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let name = entry
                .get("tool_name")
                .or_else(|| entry.get("name"))
                .and_then(|value| value.as_str())?;
            let arguments = entry
                .get("args")
                .or_else(|| entry.get("arguments"))
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            let id = entry
                .get("id")
                .and_then(|value| value.as_str())
                .map(|value| value.to_string())
                .unwrap_or_else(|| format!("tc-{index}"));
            Some(kernel_contracts::ToolCallRef {
                id,
                name: name.to_string(),
                arguments,
            })
        })
        .collect()
}

fn merge_runtime_evidence_result(
    result: Option<serde_json::Value>,
    runtime_profile: &RuntimeProfileMetadata,
    host_asset_profile: &HostAssetProfile,
    command_decision: ControlledCommandDecision,
) -> Option<serde_json::Value> {
    let runtime_profile_value = serde_json::to_value(runtime_profile).ok()?;
    let host_asset_profile_value = serde_json::to_value(host_asset_profile).ok()?;
    let policy_decision = serde_json::json!({
        "decision": command_decision.as_str(),
        "direct_execution_allowed": command_decision.direct_execution_allowed(),
        "approval_required": command_decision.approval_required(),
        "default_decision": host_asset_profile.command_policy.default_decision,
        "high_risk_requires_approval": host_asset_profile.command_policy.high_risk_requires_approval,
    });
    let result = match result {
        Some(serde_json::Value::Object(mut object)) => {
            object.insert("runtime_profile".to_string(), runtime_profile_value);
            object.insert("host_asset_profile".to_string(), host_asset_profile_value);
            object.insert(
                "asset_profile_version".to_string(),
                serde_json::Value::String(host_asset_profile.evidence_version()),
            );
            object.insert("policy_decision".to_string(), policy_decision);
            object.insert(
                "evidence_refs".to_string(),
                serde_json::json!(["host_asset_profile", "policy_decision", "runtime_receipt"]),
            );
            serde_json::Value::Object(object)
        }
        Some(value) => serde_json::json!({
            "value": value,
            "runtime_profile": runtime_profile_value,
            "host_asset_profile": host_asset_profile_value,
            "asset_profile_version": host_asset_profile.evidence_version(),
            "policy_decision": policy_decision,
            "evidence_refs": ["host_asset_profile", "policy_decision", "runtime_receipt"]
        }),
        None => serde_json::json!({
            "runtime_profile": runtime_profile_value,
            "host_asset_profile": host_asset_profile_value,
            "asset_profile_version": host_asset_profile.evidence_version(),
            "policy_decision": policy_decision,
            "evidence_refs": ["host_asset_profile", "policy_decision", "runtime_receipt"]
        }),
    };
    Some(redact_receipt_result(result))
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlatformHeartbeatResponse {
    pub acknowledged: bool,
    pub server_timestamp: DateTime<Utc>,
    pub pending_commands: u32,
    pub config_updates: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlatformDeliveryHandoffRequest {
    pub request_id: String,
    pub organization_id: String,
    pub product: SellableProductLine,
    pub agent_id: String,
    pub credential_ref: String,
    pub auth_type: String,
    pub metadata: serde_json::Value,
}

impl PlatformDeliveryHandoffRequest {
    pub fn handshake_contract(&self) -> DeliveryHandshakeRequest {
        DeliveryHandshakeRequest {
            organization_id: self.organization_id.clone(),
            product: self.product,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlatformDeliveryHandoffResponse {
    pub request_id: String,
    pub receipt_id: String,
    pub binding: DeliveryHandshakeResponse,
    #[serde(default)]
    pub remote_context: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlatformTask {
    pub task_id: String,
    pub task_type: String,
    pub payload: serde_json::Value,
    pub assigned_at: DateTime<Utc>,
    pub deadline: Option<DateTime<Utc>>,
    pub priority: TaskPriority,
    pub source: TaskSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskPriority {
    Low,
    Normal,
    High,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskSource {
    Organization,
    Fleet,
    Direct,
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlatformTaskAck {
    pub task_id: String,
    pub agin: String,
    pub status: TaskAckStatus,
    pub result: Option<serde_json::Value>,
    pub error: Option<String>,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
    pub completed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskAckStatus {
    Accepted,
    InProgress,
    Completed,
    Failed,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlatformCommand {
    pub command_id: String,
    pub command_type: String,
    pub payload: serde_json::Value,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
    pub issued_at: DateTime<Utc>,
    pub issuer: String,
    pub timeout_seconds: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlatformCommandAck {
    pub command_id: String,
    pub agin: String,
    pub success: bool,
    pub result: Option<serde_json::Value>,
    pub error: Option<String>,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
    pub completed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlatformReceiptEvidence {
    pub product: String,
    pub evidence_type: String,
    pub accepted: bool,
    pub status: String,
    pub source: String,
    pub command_id: String,
    pub agin: String,
    pub receipt_status: RuntimeReceiptStatus,
    pub result: Option<serde_json::Value>,
    pub error: Option<String>,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
    #[serde(default)]
    pub correlation_id: Option<String>,
    #[serde(default)]
    pub risk_level: Option<String>,
    #[serde(default)]
    pub approval_required: Option<bool>,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub source_conversation_id: Option<String>,
    #[serde(default)]
    pub source_message_id: Option<String>,
    pub generated_at: DateTime<Utc>,
}

impl PlatformReceiptEvidence {
    fn task(
        task_id: &str,
        agin: &str,
        status: RuntimeReceiptStatus,
        result: Option<serde_json::Value>,
        error: Option<String>,
        runtime_profile: RuntimeProfileMetadata,
    ) -> Self {
        let correlation_id = result_string_field(&result, "correlation_id");
        let risk_level = result_string_field(&result, "risk_level");
        let approval_required = result_bool_field(&result, "approval_required");
        let evidence_refs = result_string_list_field(&result, "evidence_refs");
        let error_code = result_string_field(&result, "error_code");
        let source_conversation_id = result_string_field(&result, "source_conversation_id");
        let source_message_id = result_string_field(&result, "source_message_id");
        Self {
            product: "agent_x".to_string(),
            evidence_type: "task_execution_receipt".to_string(),
            accepted: matches!(status, RuntimeReceiptStatus::Completed),
            status: if matches!(status, RuntimeReceiptStatus::Completed) {
                "accepted".to_string()
            } else {
                "blocked".to_string()
            },
            source: "AGENT X/crates/product-agentx/src/platform.rs".to_string(),
            command_id: task_id.to_string(),
            agin: agin.to_string(),
            receipt_status: status,
            result,
            error,
            runtime_profile,
            correlation_id,
            risk_level,
            approval_required,
            evidence_refs,
            error_code,
            source_conversation_id,
            source_message_id,
            generated_at: Utc::now(),
        }
    }
}

fn result_string_field(result: &Option<serde_json::Value>, key: &str) -> Option<String> {
    result
        .as_ref()
        .and_then(|value| value.get(key))
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn result_bool_field(result: &Option<serde_json::Value>, key: &str) -> Option<bool> {
    result
        .as_ref()
        .and_then(|value| value.get(key))
        .and_then(|value| value.as_bool())
}

fn result_string_list_field(result: &Option<serde_json::Value>, key: &str) -> Vec<String> {
    result
        .as_ref()
        .and_then(|value| value.get(key))
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str())
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlatformSession {
    pub endpoint: PlatformEndpoint,
    pub state: PlatformConnectionState,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
    pub token: Option<String>,
    pub refresh_token: Option<String>,
    pub organization_id: Option<String>,
    pub fleet_id: Option<String>,
    pub agent_id: Option<String>,
    #[serde(default)]
    pub instance_id: Option<String>,
    pub credential_ref: Option<String>,
    pub connected_at: Option<DateTime<Utc>>,
    pub last_heartbeat_at: Option<DateTime<Utc>>,
    pub heartbeat_interval_ms: u64,
    pub retry_count: u32,
    pub max_retries: u32,
    /// B2.6：session token 过期时间。B3 接入 EOS OIDC 后从 JWT `exp` 解析；
    /// 当前 R+18 路径下为 None（IM 自签 envelope 不携带 session token TTL）。
    /// load_session 时如非 None 且已过期，应触发 `refresh_token_http()`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
    /// B2.6：session token 携带的能力 scope 列表。B3 接入 EOS 后从
    /// `PrincipalClaims.scopes` 反序列化；用于 capability call 前的本地预检
    /// （在调远程 authz 之前剔除明显越权请求）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
}

impl Default for PlatformSession {
    fn default() -> Self {
        Self {
            endpoint: PlatformEndpoint::from_base_url(""),
            state: PlatformConnectionState::Disconnected,
            runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
            token: None,
            refresh_token: None,
            organization_id: None,
            fleet_id: None,
            agent_id: None,
            instance_id: None,
            credential_ref: None,
            connected_at: None,
            last_heartbeat_at: None,
            heartbeat_interval_ms: 30_000,
            retry_count: 0,
            max_retries: 5,
            expires_at: None,
            scopes: Vec::new(),
        }
    }
}

impl PlatformSession {
    /// B2.6：判断 session token 是否已过期。
    ///
    /// 返回 false 当：
    /// - `expires_at` 为 None（R+18 路径无 TTL）
    /// - `expires_at > now()`
    ///
    /// 返回 true 当 `expires_at <= now()`。B3 接入后，runtime 应在每次
    /// platform 调用前调本方法，过期则触发 `refresh_token_http()`。
    pub fn is_token_expired(&self) -> bool {
        match self.expires_at {
            Some(exp) => Utc::now() >= exp,
            None => false,
        }
    }

    /// B2.6：检查 session 是否声明持有给定 scope。
    ///
    /// 当 `scopes` 为空时（R+18 路径）返回 true（不限制）；
    /// 当 `scopes` 非空时只允许命中列表内的 scope。
    pub fn has_scope(&self, scope: &str) -> bool {
        if self.scopes.is_empty() {
            return true;
        }
        self.scopes.iter().any(|s| s == scope)
    }
}

fn normalize_platform_base_url(base_url: &str) -> String {
    base_url.trim().trim_end_matches('/').to_string()
}

pub fn insecure_platform_http_allowed_for_dev() -> bool {
    std::env::var("AGENTX_ALLOW_INSECURE_PLATFORM_HTTP_FOR_DEV")
        .map(|value| value.trim() == "1")
        .unwrap_or(false)
}

pub fn validate_platform_base_url(base_url: &str) -> Result<(), PlatformError> {
    let parsed = Url::parse(&normalize_platform_base_url(base_url)).map_err(|e| {
        PlatformError::ConfigError(format!("platform endpoint URL is invalid: {e}"))
    })?;
    match parsed.scheme() {
        "https" => Ok(()),
        "http" if platform_url_is_loopback(&parsed) => Ok(()),
        "http" if insecure_platform_http_allowed_for_dev() => Ok(()),
        "http" => Err(PlatformError::ConfigError(
            "public http platform endpoints are not allowed; use https or loopback http"
                .to_string(),
        )),
        scheme => Err(PlatformError::ConfigError(format!(
            "unsupported platform endpoint scheme: {scheme}"
        ))),
    }
}

pub fn validate_platform_endpoint(endpoint: &PlatformEndpoint) -> Result<(), PlatformError> {
    validate_platform_base_url(&endpoint.base_url)?;
    validate_platform_base_url(&endpoint.auth_endpoint)?;
    validate_platform_base_url(&endpoint.heartbeat_endpoint)?;
    validate_platform_base_url(&endpoint.task_poll_endpoint)?;
    validate_platform_base_url(&endpoint.command_endpoint)?;
    validate_platform_base_url(&endpoint.event_endpoint)?;
    Ok(())
}

fn platform_url_is_loopback(url: &Url) -> bool {
    matches!(
        url.host_str(),
        Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
    )
}

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("not connected to platform")]
    NotConnected,
    #[error("authentication failed: {0}")]
    AuthenticationFailed(String),
    #[error("token expired")]
    TokenExpired,
    #[error("authentication credentials missing: {0}")]
    MissingCredential(String),
    #[error("heartbeat failed: {0}")]
    HeartbeatFailed(String),
    #[error("task poll failed: {0}")]
    TaskPollFailed(String),
    #[error("command ack failed: {0}")]
    CommandAckFailed(String),
    #[error("connection failed: {0}")]
    ConnectionFailed(String),
    #[error("max retries exceeded: {0}/{1}")]
    MaxRetriesExceeded(u32, u32),
    #[error("http request failed: {0}")]
    HttpFailed(String),
    #[error("http status {status}: {body}")]
    HttpError { status: u16, body: String },
    #[error("rate limited, retry after {0}s")]
    RateLimited(u64),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("config error: {0}")]
    ConfigError(String),
}

struct AgentAuthHeaders {
    api_key: String,
    timestamp: String,
    signature: String,
}

pub fn runtime_agent_api_key() -> Option<String> {
    std::env::var("AGENTX_AGENT_API_KEY")
        .ok()
        .or_else(|| std::env::var("AGENTX_API_KEY").ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub fn runtime_agent_api_secret() -> Option<String> {
    std::env::var("AGENTX_AGENT_API_SECRET")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RetryStrategy {
    None,
    Fixed {
        interval_ms: u64,
        max_retries: u32,
    },
    ExponentialBackoff {
        base_ms: u64,
        max_retries: u32,
        max_interval_ms: u64,
    },
}

impl Default for RetryStrategy {
    fn default() -> Self {
        Self::ExponentialBackoff {
            base_ms: 1000,
            max_retries: 5,
            max_interval_ms: 60_000,
        }
    }
}

impl RetryStrategy {
    pub fn compute_delay(&self, attempt: u32) -> Option<Duration> {
        match self {
            Self::None => None,
            Self::Fixed {
                interval_ms,
                max_retries,
            } => {
                if attempt >= *max_retries {
                    None
                } else {
                    Some(Duration::from_millis(*interval_ms))
                }
            }
            Self::ExponentialBackoff {
                base_ms,
                max_retries,
                max_interval_ms,
            } => {
                if attempt >= *max_retries {
                    None
                } else {
                    let delay_ms = base_ms.saturating_mul(2u64.saturating_pow(attempt));
                    let capped = delay_ms.min(*max_interval_ms);
                    Some(Duration::from_millis(capped))
                }
            }
        }
    }
}

pub struct PlatformClient {
    session: PlatformSession,
    storage_path: PathBuf,
    http_client: reqwest::Client,
    retry_strategy: RetryStrategy,
}

impl PlatformClient {
    pub fn new(storage_path: PathBuf) -> Self {
        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .no_proxy()
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            session: PlatformSession::default(),
            storage_path,
            http_client,
            retry_strategy: RetryStrategy::default(),
        }
    }

    pub fn with_retry_strategy(mut self, strategy: RetryStrategy) -> Self {
        self.retry_strategy = strategy;
        self
    }

    fn safe_receipt_file_name(id: &str) -> String {
        id.chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
                    ch
                } else {
                    '_'
                }
            })
            .collect()
    }

    fn persist_receipt_evidence(
        &self,
        evidence: &PlatformReceiptEvidence,
    ) -> Result<(), PlatformError> {
        let receipt_dir = self.storage_path.join("task_receipts");
        std::fs::create_dir_all(&receipt_dir)?;
        let receipt_file_name = format!(
            "{}.json",
            Self::safe_receipt_file_name(&evidence.command_id)
        );
        let mut evidence = evidence.clone();
        let mut result = redact_receipt_result(
            evidence
                .result
                .take()
                .unwrap_or_else(|| serde_json::json!({})),
        );
        if let Some(object) = result.as_object_mut() {
            object.insert(
                "command_result_ref".to_string(),
                serde_json::Value::String(format!("task_receipts/{receipt_file_name}")),
            );
            object.insert(
                "policy_decision_ref".to_string(),
                serde_json::Value::String("policy_decision".to_string()),
            );
            object.insert(
                "command_store_state".to_string(),
                serde_json::Value::String("receipt_persisted".to_string()),
            );
            object
                .entry("evidence_refs".to_string())
                .or_insert_with(|| {
                    serde_json::json!(["host_asset_profile", "policy_decision", "runtime_receipt"])
                });
            object
                .entry("policy_decision".to_string())
                .or_insert_with(|| {
                    serde_json::json!({
                        "decision": "allowed",
                        "direct_execution_allowed": true,
                        "approval_required": false
                    })
                });
        }
        evidence.result = Some(result);
        let evidence_json = serde_json::to_string_pretty(&evidence)?;
        std::fs::write(receipt_dir.join(&receipt_file_name), &evidence_json)?;
        if evidence.accepted {
            let delivery_dir = self
                .storage_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join("delivery");
            std::fs::create_dir_all(&delivery_dir)?;
            std::fs::write(
                delivery_dir.join("agentx_task_execution_receipt.json"),
                evidence_json,
            )?;
        }
        Ok(())
    }

    pub fn session(&self) -> &PlatformSession {
        &self.session
    }

    pub fn from_session(storage_path: PathBuf, session: PlatformSession) -> Self {
        let mut client = Self::new(storage_path);
        client.session = session;
        client
    }

    /// G3 gap-2 fix：AGIN 路径在 register-with-AGIN 拿到 runtime_credential 后，
    /// 直接在本地建立 Authenticated session（无需再走 connect/authenticate HTTP）。
    ///
    /// Session 内：
    /// - `token`         = api_key  （agent_auth() 从此字段读 api_key）
    /// - `refresh_token` = api_secret（agent_auth() 从此字段读 secret，**不入日志**）
    /// - `agent_id`      = external_agin
    /// - `state`         = Authenticated
    ///
    /// 调用方负责持久化：`client.save_session()?`。
    pub fn build_agin_session(
        storage_path: PathBuf,
        base_url: &str,
        external_agin: &str,
        organization_id: &str,
        fleet_id: Option<&str>,
        credential_ref: &str,
        api_key: &str,
        api_secret: &str,
    ) -> Self {
        let endpoint = PlatformEndpoint::from_base_url(base_url);
        let session = PlatformSession {
            endpoint,
            state: PlatformConnectionState::Authenticated,
            token: Some(api_key.to_string()),
            // refresh_token 存 api_secret — 与 agent_auth() 读取约定对齐。
            // secret 绝对不出现在任何 tracing/log 路径；此处仅存内存+明文 sidecar 0600。
            refresh_token: Some(api_secret.to_string()),
            organization_id: Some(organization_id.to_string()),
            fleet_id: fleet_id.map(|s| s.to_string()),
            agent_id: Some(external_agin.to_string()),
            instance_id: None,
            credential_ref: Some(credential_ref.to_string()),
            connected_at: Some(Utc::now()),
            last_heartbeat_at: None,
            heartbeat_interval_ms: 30_000,
            retry_count: 0,
            max_retries: 5,
            expires_at: None,
            scopes: Vec::new(),
            runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
        };
        Self::from_session(storage_path, session)
    }

    pub fn state(&self) -> PlatformConnectionState {
        self.session.state
    }

    pub fn is_connected(&self) -> bool {
        matches!(
            self.session.state,
            PlatformConnectionState::Connected | PlatformConnectionState::Authenticated
        )
    }

    pub fn connect(&mut self, endpoint: &PlatformEndpoint) -> Result<(), PlatformError> {
        validate_platform_endpoint(endpoint)?;
        self.session.state = PlatformConnectionState::Connecting;
        self.session.endpoint = endpoint.clone();
        self.session.retry_count = 0;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| PlatformError::ConnectionFailed(e.to_string()))?;

        let result = rt.block_on(self.connect_with_health_check(endpoint));

        match result {
            Ok(_) => Ok(()),
            Err(e) => {
                self.clear_authentication_state(PlatformConnectionState::Failed);
                Err(e)
            }
        }
    }

    pub async fn connect_with_health_check(
        &mut self,
        endpoint: &PlatformEndpoint,
    ) -> Result<(), PlatformError> {
        validate_platform_endpoint(endpoint)?;
        self.session.state = PlatformConnectionState::Connecting;
        self.session.endpoint = endpoint.clone();

        let mut failures = Vec::new();
        for path in &endpoint.health_paths {
            let health_url = format!("{}{}", endpoint.base_url, path);
            match self.http_get(&health_url, None).await {
                Ok(_) => {
                    self.session.retry_count = 0;
                    self.session.state = PlatformConnectionState::Connected;
                    self.session.connected_at = Some(Utc::now());
                    self.save_session()?;
                    return Ok(());
                }
                Err(error) => failures.push(format!("{path}: {error}")),
            }
        }

        self.clear_authentication_state(PlatformConnectionState::Failed);
        Err(PlatformError::ConnectionFailed(format!(
            "health check failed: {}",
            failures.join("; ")
        )))
    }

    fn clear_authentication_state(&mut self, state: PlatformConnectionState) {
        self.session.state = state;
        self.session.token = None;
        self.session.refresh_token = None;
        self.session.organization_id = None;
        self.session.fleet_id = None;
        self.session.agent_id = None;
        self.session.instance_id = None;
        self.session.credential_ref = None;
        self.session.connected_at = None;
        self.session.last_heartbeat_at = None;
    }

    fn fail_authentication(&mut self) {
        self.clear_authentication_state(PlatformConnectionState::Failed);
        if self.session_path().exists() {
            let _ = self.save_session();
        }
    }

    fn request_id(prefix: &str, stable_parts: &[&str]) -> String {
        let material = stable_parts.join("|");
        let digest = Sha256::digest(material.as_bytes());
        format!("agentx-{prefix}-{}", hex::encode(&digest[..16]))
    }

    fn credential_ref_from_response(
        value: &serde_json::Value,
        fallback: Option<&str>,
    ) -> Option<String> {
        value
            .get("credential_ref")
            .or_else(|| {
                value
                    .get("credential")
                    .and_then(|v| v.get("credential_ref"))
            })
            .or_else(|| {
                value
                    .get("credentials")
                    .and_then(|v| v.get("credential_ref"))
            })
            .or_else(|| value.get("id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| fallback.map(ToOwned::to_owned))
    }

    fn json_claim<'a>(value: &'a serde_json::Value, names: &[&str]) -> Option<&'a str> {
        for name in names {
            if let Some(claim) = value.get(*name).and_then(|v| v.as_str()) {
                let claim = claim.trim();
                if !claim.is_empty() {
                    return Some(claim);
                }
            }
            if let Some(claim) = value
                .get("binding")
                .and_then(|v| v.get(*name))
                .and_then(|v| v.as_str())
            {
                let claim = claim.trim();
                if !claim.is_empty() {
                    return Some(claim);
                }
            }
        }
        None
    }

    fn validate_identity_claims(
        context: &str,
        claims: &HashMap<String, serde_json::Value>,
        agin: &str,
        organization_id: &str,
        fleet_id: Option<&str>,
        credential_ref: &str,
    ) -> Result<(), PlatformError> {
        let value = serde_json::to_value(claims)
            .map_err(|e| PlatformError::AuthenticationFailed(e.to_string()))?;
        let agent_claim = Self::json_claim(&value, &["agent_id", "agin"]).ok_or_else(|| {
            PlatformError::AuthenticationFailed(format!("{context} missing agent_id"))
        })?;
        if agent_claim != agin {
            return Err(PlatformError::AuthenticationFailed(format!(
                "{context} agent_id does not match authenticated agent"
            )));
        }
        let org_claim =
            Self::json_claim(&value, &["organization_id", "org_id"]).ok_or_else(|| {
                PlatformError::AuthenticationFailed(format!("{context} missing organization_id"))
            })?;
        if org_claim != organization_id {
            return Err(PlatformError::AuthenticationFailed(format!(
                "{context} organization_id does not match authenticated organization_id"
            )));
        }
        if let Some(expected_fleet) = fleet_id {
            let fleet_claim = Self::json_claim(&value, &["fleet_id"]).ok_or_else(|| {
                PlatformError::AuthenticationFailed(format!("{context} missing fleet_id"))
            })?;
            if fleet_claim != expected_fleet {
                return Err(PlatformError::AuthenticationFailed(format!(
                    "{context} fleet_id does not match authenticated fleet_id"
                )));
            }
        }
        let credential_claim = Self::json_claim(&value, &["credential_ref"]).ok_or_else(|| {
            PlatformError::AuthenticationFailed(format!("{context} missing credential_ref"))
        })?;
        if credential_claim != credential_ref {
            return Err(PlatformError::AuthenticationFailed(format!(
                "{context} credential_ref does not match authenticated credential_ref"
            )));
        }
        Ok(())
    }

    fn organization_from_response(
        value: &serde_json::Value,
        runtime_agent: &RuntimeAgentSummary,
    ) -> String {
        value
            .get("organization_id")
            .or_else(|| value.get("binding").and_then(|v| v.get("organization_id")))
            .or_else(|| value.get("org_id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| runtime_agent.organization_id.clone())
    }

    fn fleet_from_response(
        value: &serde_json::Value,
        runtime_agent: &RuntimeAgentSummary,
    ) -> Option<String> {
        value
            .get("fleet_id")
            .or_else(|| value.get("binding").and_then(|v| v.get("fleet_id")))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| runtime_agent.fleet_id.clone())
    }

    pub async fn authenticate_http(
        &mut self,
        agin: &str,
        fingerprint: &str,
        agent_name: &str,
        agent_version: &str,
        instance_id: &str,
        api_key: &str,
    ) -> Result<PlatformAuthResponse, PlatformError> {
        if !self.is_connected() {
            return Err(PlatformError::NotConnected);
        }
        self.validate_session_endpoint()?;

        let organization_id = std::env::var("AGENTX_ORGANIZATION_ID")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                PlatformError::MissingCredential("AGENTX_ORGANIZATION_ID is required".to_string())
            })?;
        let fleet_id = std::env::var("AGENTX_FLEET_ID")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let api_secret = runtime_agent_api_secret().ok_or_else(|| {
            PlatformError::MissingCredential("AGENTX_AGENT_API_SECRET is required".to_string())
        })?;
        let host_asset_profile = HostAssetProfile::collect(instance_id);
        // registered_by 仍标 deprecated 但 HMAC fallthrough 需保留,抑制告警。
        #[allow(deprecated)]
        let request = RegisterRuntimeAgentRequest {
            organization_id: organization_id.clone(),
            fleet_id: fleet_id.clone(),
            agent_id: agin.to_string(),
            agent_name: agent_name.to_string(),
            capabilities: vec![
                "agentx.runtime".to_string(),
                "agentx.registration".to_string(),
                "agentx.delivery".to_string(),
                "agentx.host_asset_profile".to_string(),
                "agentx.controlled_command_receipt".to_string(),
                "fleet.node.bootstrap".to_string(),
                "fleet.deployment.install".to_string(),
                "fleet.health.check".to_string(),
                "fleet.evidence.collect".to_string(),
            ],
            metadata: Some(serde_json::json!({
                "fingerprint": fingerprint,
                "node_id": instance_id,
                "roles": ["agent-runtime"],
                "node_group": "single-node",
                "labels": [
                    {"key": "runtime_profile", "value": "agentx-runtime"},
                    {"key": "service_manager", "value": host_asset_profile.service_manager.clone().unwrap_or_else(|| "unknown".to_string())}
                ],
                "host_fingerprint": {
                    "algorithm": "sha256",
                    "value_hash": fingerprint,
                    "source": "agentx_identity_fingerprint"
                },
                "os": host_asset_profile.os.clone(),
                "arch": host_asset_profile.arch.clone(),
                "install_profile": host_asset_profile.service_manager.clone().unwrap_or_else(|| "agentx-fleet-node".to_string()),
                "agent_version": agent_version,
                "instance_id": instance_id,
                "runtime_profile": self.session.runtime_profile,
                "host_asset_profile": &host_asset_profile,
                "asset_profile_version": host_asset_profile.evidence_version(),
            })),
            // flag-day(kent 窗口):registered_by 停填走 Default(EOS HMAC fallthrough 同步删);
            // daemon 走 AGIN 不需自报 principal。3 token 字段亦走 Default。
            agent_id_card: None,
            // P0 D4: node identity fields for customer_nodes population on EOS side.
            host_fingerprint: Some(fingerprint.to_string()),
            os: Some(host_asset_profile.os.clone()),
            arch: Some(host_asset_profile.arch.clone()),
            agent_version: Some(agent_version.to_string()),
            runtime_profile: Some(
                format!("{:?}", self.session.runtime_profile.primary_level)
                    .to_lowercase()
                    .replace("l3fullagentruntime", "L3")
                    .replace("l4developerhandoff", "L4-developer")
                    .replace("l4enterprisehandoff", "L4-enterprise"),
            ),
            // HMAC-signed platform path carries no activation grant (bootstrap-only field).
            activation_grant: None,
            // 停列的 install_token/target_id/install_token_envelope 走 Default(待 backend 步③删字段)。
            ..Default::default()
        };
        let auth_payload = runtime_hmac_payloads::register_runtime_agent(&organization_id, agin);
        let timestamp = Utc::now().timestamp().to_string();
        let mut mac = HmacSha256::new_from_slice(api_secret.as_bytes())
            .map_err(|e| PlatformError::AuthenticationFailed(format!("signature init: {}", e)))?;
        mac.update(format!("{timestamp}.{auth_payload}").as_bytes());
        let auth = AgentAuthHeaders {
            api_key: api_key.to_string(),
            timestamp,
            signature: hex::encode(mac.finalize().into_bytes()),
        };

        let register_request_id =
            Self::request_id("register", &[&organization_id, agin, instance_id]);
        let url = self.session.endpoint.register_url();
        let result = match self
            .http_post_with_auth_retry(
                &url,
                &request,
                &auth,
                agin,
                &organization_id,
                &register_request_id,
            )
            .await
        {
            Ok(result) => result,
            Err(error) => {
                self.fail_authentication();
                return Err(error);
            }
        };
        let runtime_agent: RuntimeAgentSummary = serde_json::from_value(result.clone())
            .map_err(|e| PlatformError::AuthenticationFailed(e.to_string()))?;
        let registered_organization = Self::organization_from_response(&result, &runtime_agent);
        let registered_fleet = Self::fleet_from_response(&result, &runtime_agent);
        let credential_ref = Self::credential_ref_from_response(&result, Some(&runtime_agent.id));
        if registered_organization != organization_id {
            self.fail_authentication();
            return Err(PlatformError::AuthenticationFailed(
                "registered organization_id does not match requested organization_id".to_string(),
            ));
        }
        if let Some(requested) = fleet_id.as_deref() {
            match registered_fleet.as_deref() {
                Some(registered) if registered == requested => {}
                Some(_) => {
                    self.fail_authentication();
                    return Err(PlatformError::AuthenticationFailed(
                        "registered fleet_id does not match requested fleet_id".to_string(),
                    ));
                }
                None => {
                    self.fail_authentication();
                    return Err(PlatformError::AuthenticationFailed(
                        "registration response missing requested fleet_id".to_string(),
                    ));
                }
            }
        }
        let credential_ref = credential_ref.ok_or_else(|| {
            PlatformError::AuthenticationFailed(
                "registration response missing credential_ref".to_string(),
            )
        })?;

        let login_url = self.session.endpoint.login_url();
        let login_body = serde_json::json!({
            "agent_id": agin,
            "agin": agin,
            "instance_id": instance_id,
            "organization_id": organization_id,
            "fleet_id": fleet_id,
            "credential_ref": credential_ref,
            "audit": {
                "actor": agin,
                "actor_source": "agentx",
                "action": "runtime_agent_login",
                "request_id": Self::request_id("login", &[&organization_id, agin, instance_id]),
                "occurred_at": Utc::now(),
            }
        });
        let login_request_id = Self::request_id("login", &[&organization_id, agin, instance_id]);
        let login_result = match self
            .http_post_with_auth_retry(
                &login_url,
                &login_body,
                &auth,
                agin,
                &organization_id,
                &login_request_id,
            )
            .await
        {
            Ok(result) => result,
            Err(error) => {
                self.fail_authentication();
                return Err(error);
            }
        };
        let session_token = login_result
            .get("token")
            .or_else(|| login_result.get("access_token"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| api_key.to_string());
        let response_refresh_token = login_result
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned);
        let session_refresh_token = api_secret;
        let login_credential_ref = Self::credential_ref_from_response(
            &login_result,
            Some(&credential_ref),
        )
        .ok_or_else(|| {
            PlatformError::AuthenticationFailed("login response missing credential_ref".to_string())
        })?;
        let login_org = login_result
            .get("organization_id")
            .or_else(|| {
                login_result
                    .get("binding")
                    .and_then(|v| v.get("organization_id"))
            })
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(&registered_organization);
        if login_org != registered_organization {
            self.fail_authentication();
            return Err(PlatformError::AuthenticationFailed(
                "login organization_id does not match registration organization_id".to_string(),
            ));
        }
        let login_fleet = login_result
            .get("fleet_id")
            .or_else(|| login_result.get("binding").and_then(|v| v.get("fleet_id")))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| registered_fleet.clone());
        if let (Some(expected), Some(actual)) =
            (registered_fleet.as_deref(), login_fleet.as_deref())
        {
            if expected != actual {
                self.fail_authentication();
                return Err(PlatformError::AuthenticationFailed(
                    "login fleet_id does not match registration fleet_id".to_string(),
                ));
            }
        }

        self.session.token = Some(session_token.clone());
        self.session.refresh_token = Some(session_refresh_token.clone());
        self.session.organization_id = Some(registered_organization.clone());
        self.session.fleet_id = login_fleet.clone();
        self.session.agent_id = Some(agin.to_string());
        self.session.instance_id = Some(instance_id.to_string());
        self.session.credential_ref = Some(login_credential_ref.clone());
        self.session.state = PlatformConnectionState::Authenticated;

        let me = self.get_me_http().await.map_err(|e| {
            self.fail_authentication();
            e
        })?;
        Self::validate_identity_claims(
            "me",
            &me,
            agin,
            &registered_organization,
            login_fleet.as_deref(),
            &login_credential_ref,
        )?;

        let heartbeat = self
            .send_heartbeat_http(agin, instance_id, "online", 0, 0)
            .await
            .map_err(|e| {
                self.fail_authentication();
                e
            })?;
        if !heartbeat.acknowledged {
            self.fail_authentication();
            return Err(PlatformError::HeartbeatFailed(
                "platform heartbeat not acknowledged".to_string(),
            ));
        }

        let response = PlatformAuthResponse {
            success: true,
            token: Some(session_token),
            refresh_token: response_refresh_token,
            organization_id: Some(registered_organization),
            fleet_id: login_fleet,
            credential_ref: Some(login_credential_ref),
            expires_at: None,
            error: None,
        };

        if let Err(error) = self.save_session() {
            self.fail_authentication();
            return Err(error);
        }
        Ok(response)
    }

    pub fn authenticate(
        &mut self,
        agin: &str,
        fingerprint: &str,
        agent_name: &str,
        agent_version: &str,
        instance_id: &str,
        api_key: &str,
    ) -> Result<PlatformAuthResponse, PlatformError> {
        if !self.is_connected() {
            return Err(PlatformError::NotConnected);
        }

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| PlatformError::AuthenticationFailed(e.to_string()))?;

        rt.block_on(self.authenticate_http(
            agin,
            fingerprint,
            agent_name,
            agent_version,
            instance_id,
            api_key,
        ))
    }

    pub async fn delivery_handoff_http(
        &self,
        endpoint: &PlatformEndpoint,
        request: &PlatformDeliveryHandoffRequest,
        auth_token: &str,
    ) -> Result<PlatformDeliveryHandoffResponse, PlatformError> {
        validate_platform_endpoint(endpoint)?;
        if request.request_id.trim().is_empty() {
            return Err(PlatformError::ConfigError(
                "delivery handoff request_id is required".to_string(),
            ));
        }
        if request.agent_id.trim().is_empty() {
            return Err(PlatformError::ConfigError(
                "delivery handoff agent_id is required".to_string(),
            ));
        }
        if request.credential_ref.trim().is_empty() {
            return Err(PlatformError::MissingCredential(
                "delivery handoff credential_ref is required".to_string(),
            ));
        }
        if auth_token.trim().is_empty() {
            return Err(PlatformError::MissingCredential(
                "delivery handoff auth token is required".to_string(),
            ));
        }

        let url = format!(
            "{}/api/v1/delivery/handoff-receipts",
            endpoint.base_url.trim_end_matches('/')
        );
        let response = self
            .http_client
            .post(&url)
            .bearer_auth(auth_token)
            .header("X-Client", "agentx/0.1.0")
            .header("Content-Type", "application/json")
            .header(headers::REQUEST_ID, &request.request_id)
            .header(headers::PRINCIPAL_ID, &request.agent_id)
            .header(headers::PRINCIPAL_TYPE, "agent")
            .header(headers::TENANT_ID, &request.organization_id)
            .header(headers::ACTOR_SOURCE, "agentx")
            .json(request)
            .send()
            .await
            .map_err(|e| PlatformError::HttpFailed(e.to_string()))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|e| PlatformError::HttpFailed(e.to_string()))?;
        if !status.is_success() {
            return Err(PlatformError::HttpError {
                status: status.as_u16(),
                body,
            });
        }

        let value: serde_json::Value = serde_json::from_str(&body).map_err(|e| {
            PlatformError::HttpFailed(format!("handoff response parse failed: {e}"))
        })?;
        let receipt_id = value
            .get("receipt_id")
            .or_else(|| value.get("receipt").and_then(|v| v.get("receipt_id")))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                PlatformError::AuthenticationFailed(
                    "delivery handoff response missing receipt_id".to_string(),
                )
            })?
            .to_string();
        let response_request_id = value
            .get("request_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(&request.request_id)
            .to_string();
        if response_request_id != request.request_id {
            return Err(PlatformError::AuthenticationFailed(
                "delivery handoff response request_id does not match request".to_string(),
            ));
        }

        let binding_value = value
            .get("binding")
            .cloned()
            .unwrap_or_else(|| value.clone());
        let binding = if let Ok(binding) =
            serde_json::from_value::<DeliveryHandshakeResponse>(binding_value.clone())
        {
            binding
        } else {
            let binding_id = Self::json_claim(&binding_value, &["binding_id"])
                .ok_or_else(|| {
                    PlatformError::AuthenticationFailed(
                        "delivery handoff response missing binding_id".to_string(),
                    )
                })?
                .to_string();
            let credential_ref = Self::credential_ref_from_response(&binding_value, None)
                .ok_or_else(|| {
                    PlatformError::AuthenticationFailed(
                        "delivery handoff response missing credential_ref".to_string(),
                    )
                })?;
            let organization_id = Self::json_claim(&binding_value, &["organization_id", "org_id"])
                .unwrap_or(&request.organization_id)
                .to_string();
            let accepted_at = value
                .get("accepted_at")
                .or_else(|| binding_value.get("accepted_at"))
                .and_then(|v| v.as_str())
                .and_then(|v| DateTime::parse_from_rfc3339(v).ok())
                .map(|dt| dt.with_timezone(&Utc))
                .unwrap_or_else(Utc::now);
            let remote_context = value
                .get("remote_context")
                .or_else(|| value.get("context"))
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            DeliveryHandshakeResponse {
                status: DeliveryBindingStatus::Bound,
                binding_id,
                credential_ref,
                organization_id,
                product: request.product,
                accepted_at,
                context: remote_context,
            }
        };

        if binding.status != DeliveryBindingStatus::Bound {
            return Err(PlatformError::AuthenticationFailed(
                "delivery handoff was not accepted as bound".to_string(),
            ));
        }
        if binding.organization_id != request.organization_id {
            return Err(PlatformError::AuthenticationFailed(
                "delivery handoff organization_id does not match request".to_string(),
            ));
        }
        if binding.product != request.product {
            return Err(PlatformError::AuthenticationFailed(
                "delivery handoff product does not match request".to_string(),
            ));
        }
        if binding.credential_ref.trim().is_empty()
            || binding.credential_ref != request.credential_ref
        {
            return Err(PlatformError::AuthenticationFailed(
                "delivery handoff credential_ref does not match request credential_ref".to_string(),
            ));
        }

        let remote_context = value
            .get("remote_context")
            .or_else(|| value.get("context"))
            .cloned()
            .unwrap_or_else(|| binding.context.clone());

        Ok(PlatformDeliveryHandoffResponse {
            request_id: response_request_id,
            receipt_id,
            binding,
            remote_context,
        })
    }

    pub fn delivery_handoff(
        &self,
        endpoint: &PlatformEndpoint,
        request: &PlatformDeliveryHandoffRequest,
        auth_token: &str,
    ) -> Result<PlatformDeliveryHandoffResponse, PlatformError> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| PlatformError::HttpFailed(e.to_string()))?;
        rt.block_on(self.delivery_handoff_http(endpoint, request, auth_token))
    }

    fn agent_auth(&self, payload: &str) -> Result<AgentAuthHeaders, PlatformError> {
        let api_key = self.session.token.as_deref().ok_or_else(|| {
            PlatformError::MissingCredential(
                "agent api key missing from platform session".to_string(),
            )
        })?;
        let secret = self.session.refresh_token.as_deref().ok_or_else(|| {
            PlatformError::MissingCredential(
                "agent api secret missing from platform session".to_string(),
            )
        })?;
        let timestamp = Utc::now().timestamp().to_string();
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
            .map_err(|e| PlatformError::AuthenticationFailed(format!("signature init: {}", e)))?;
        mac.update(format!("{timestamp}.{payload}").as_bytes());
        Ok(AgentAuthHeaders {
            api_key: api_key.to_string(),
            timestamp,
            signature: hex::encode(mac.finalize().into_bytes()),
        })
    }

    pub async fn send_heartbeat_http(
        &mut self,
        agin: &str,
        instance_id: &str,
        status: &str,
        uptime_seconds: u64,
        task_count: u32,
    ) -> Result<PlatformHeartbeatResponse, PlatformError> {
        if self.session.state != PlatformConnectionState::Authenticated {
            return Err(PlatformError::NotConnected);
        }
        self.validate_session_endpoint()?;

        let organization_id = self.session.organization_id.clone().ok_or_else(|| {
            PlatformError::HeartbeatFailed(
                "organization_id missing from platform session".to_string(),
            )
        })?;
        let host_asset_profile = HostAssetProfile::collect(instance_id);
        let request = RuntimeHeartbeatRequest {
            organization_id,
            fleet_id: self.session.fleet_id.clone(),
            agent_id: agin.to_string(),
            status: match status {
                "idle" => RuntimeAgentStatus::Idle,
                "offline" => RuntimeAgentStatus::Offline,
                "error" | "failed" => RuntimeAgentStatus::Error,
                _ => RuntimeAgentStatus::Online,
            },
            metrics: RuntimeHeartbeatMetrics {
                cpu_usage: 0.0,
                memory_total_mb: 0,
                memory_used_mb: 0,
                uptime_seconds,
                task_status: if task_count == 0 {
                    RuntimeWorkStatus::Idle
                } else {
                    RuntimeWorkStatus::Busy
                },
                current_task_id: Some(host_asset_profile.evidence_version()),
                active_connections: 1,
                event_queue_size: task_count,
                os_platform: host_asset_profile.os.clone(),
                os_hostname: host_asset_profile.hostname.clone(),
                runtime_version: host_asset_profile.runtime_version.clone(),
            },
            host_governance: Some(serde_json::json!({
                "permission_level": host_asset_profile.permission_level,
                "allowed_actions": host_governance_allowed_actions_for_level(&host_asset_profile.permission_level),
                "policy_decision": {
                    "default_decision": host_asset_profile.command_policy.default_decision,
                    "high_risk_requires_approval": host_asset_profile.command_policy.high_risk_requires_approval,
                    "free_shell_generalization": "forbidden"
                },
                "last_receipt_id": serde_json::Value::Null,
                "service_manager": host_asset_profile.service_manager,
                "runtime_profile": "fleet_node_agent"
            })),
            reported_by: PrincipalRef::new(agin.to_string(), PrincipalType::Agent),
            // WP-H additive field: emitted_at timestamp (None = not yet filled by daemon WP-H)
            emitted_at: Some(Utc::now()),
        };

        let auth_payload = runtime_hmac_payloads::record_runtime_heartbeat(
            &request.organization_id,
            &request.agent_id,
            request.status,
        );
        let auth = self.agent_auth(&auth_payload)?;
        let url = format!(
            "{}/{}/heartbeats",
            self.session.endpoint.heartbeat_endpoint, agin
        );
        let request_id =
            Self::request_id("heartbeat", &[&request.organization_id, agin, instance_id]);
        let result = self
            .http_post_with_auth_retry(
                &url,
                &request,
                &auth,
                agin,
                &request.organization_id,
                &request_id,
            )
            .await?;

        let response = Self::parse_heartbeat_response(result)?;

        self.session.last_heartbeat_at = Some(Utc::now());
        self.save_session()?;
        Ok(response)
    }

    pub fn send_heartbeat(
        &mut self,
        agin: &str,
        instance_id: &str,
        status: &str,
        uptime_seconds: u64,
        task_count: u32,
    ) -> Result<PlatformHeartbeatResponse, PlatformError> {
        if self.session.state != PlatformConnectionState::Authenticated {
            return Err(PlatformError::NotConnected);
        }

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| PlatformError::HeartbeatFailed(e.to_string()))?;

        rt.block_on(self.send_heartbeat_http(agin, instance_id, status, uptime_seconds, task_count))
    }

    pub async fn poll_tasks_http(&mut self) -> Result<Vec<PlatformTask>, PlatformError> {
        if self.session.state != PlatformConnectionState::Authenticated {
            return Err(PlatformError::NotConnected);
        }
        self.validate_session_endpoint()?;

        let Some(organization_id) = self.session.organization_id.as_deref() else {
            return Err(PlatformError::TaskPollFailed(
                "organization_id missing from platform session".to_string(),
            ));
        };
        let Some(agin) = self.session.agent_id.as_deref() else {
            return Err(PlatformError::TaskPollFailed(
                "agent_id missing from platform session".to_string(),
            ));
        };
        let auth_payload = runtime_hmac_payloads::poll_runtime_commands(organization_id, agin);
        let auth = self.agent_auth(&auth_payload)?;
        let url = format!(
            "{}/{}/commands?organization_id={}",
            self.session.endpoint.task_poll_endpoint, agin, organization_id
        );
        let result = self
            .http_get_with_auth_retry(&url, &auth, agin, organization_id)
            .await?;

        Self::parse_runtime_tasks(result)
    }

    pub fn poll_tasks(&mut self) -> Result<Vec<PlatformTask>, PlatformError> {
        if self.session.state != PlatformConnectionState::Authenticated {
            return Err(PlatformError::NotConnected);
        }

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| PlatformError::TaskPollFailed(e.to_string()))?;

        rt.block_on(self.poll_tasks_http())
    }

    fn parse_heartbeat_response(
        value: serde_json::Value,
    ) -> Result<PlatformHeartbeatResponse, PlatformError> {
        if let Ok(response) = serde_json::from_value::<PlatformHeartbeatResponse>(value.clone()) {
            return Ok(response);
        }
        let runtime_agent: RuntimeAgentSummary = serde_json::from_value(value)
            .map_err(|e| PlatformError::HeartbeatFailed(e.to_string()))?;
        Ok(PlatformHeartbeatResponse {
            acknowledged: true,
            server_timestamp: runtime_agent.last_seen_at,
            pending_commands: runtime_agent.metrics.event_queue_size,
            config_updates: Some(runtime_agent.metadata),
        })
    }

    fn parse_runtime_tasks(value: serde_json::Value) -> Result<Vec<PlatformTask>, PlatformError> {
        if let Ok(tasks) = serde_json::from_value::<Vec<PlatformTask>>(value.clone()) {
            return Ok(tasks);
        }
        let assignments: Vec<RuntimeCommandAssignmentSummary> = serde_json::from_value(value)
            .map_err(|e| PlatformError::TaskPollFailed(e.to_string()))?;
        Ok(assignments
            .into_iter()
            .map(|assignment| PlatformTask {
                task_id: assignment.command_id,
                task_type: assignment.command_type,
                payload: assignment.payload,
                assigned_at: assignment.issued_at,
                deadline: None,
                priority: TaskPriority::Normal,
                source: TaskSource::Fleet,
            })
            .collect())
    }

    pub async fn ack_task_http(
        &mut self,
        task_id: &str,
        agin: &str,
        status: TaskAckStatus,
        result: Option<serde_json::Value>,
        error: Option<String>,
    ) -> Result<(), PlatformError> {
        if self.session.state != PlatformConnectionState::Authenticated {
            return Err(PlatformError::NotConnected);
        }
        self.validate_session_endpoint()?;

        // B2.2: 保证 receipt 体含有 IM 设计宪法 §Receipt Contract 要求的 6 字段
        // （reply_text / tool_calls / risk / approval_required / evidence_refs / next_actions）。
        // 缺失字段以中性默认值填充，已有字段不覆盖。
        let result = result.map(|mut value| {
            crate::contracts::im_receipt::ensure_im_receipt_shape(&mut value);
            value
        });

        let organization_id = self.session.organization_id.clone().ok_or_else(|| {
            PlatformError::TaskPollFailed(
                "organization_id missing from platform session".to_string(),
            )
        })?;
        let fleet_id = self.session.fleet_id.clone().ok_or_else(|| {
            PlatformError::TaskPollFailed("fleet_id missing from platform session".to_string())
        })?;
        let receipt_status = match status {
            TaskAckStatus::Completed => RuntimeReceiptStatus::Completed,
            TaskAckStatus::Failed | TaskAckStatus::Rejected => RuntimeReceiptStatus::Failed,
            _ => RuntimeReceiptStatus::Delivered,
        };
        let instance_id = self.session.instance_id.as_deref().unwrap_or(agin);
        let host_asset_profile = HostAssetProfile::collect(instance_id);
        let command_decision = result
            .as_ref()
            .and_then(|value| value.get("command_type"))
            .and_then(|value| value.as_str())
            .map(ControlledCommandPolicy::classify_for_runtime)
            .unwrap_or(ControlledCommandDecision::AllowLowRiskWithReceipt);
        let result = merge_runtime_evidence_result(
            result,
            &self.session.runtime_profile,
            &host_asset_profile,
            command_decision,
        );
        let tool_call_refs = extract_tool_call_refs(&result);
        let ack = RuntimeReceiptRequest {
            organization_id: organization_id.clone(),
            fleet_id,
            command_id: task_id.to_string(),
            agent_id: agin.to_string(),
            status: receipt_status,
            result,
            error: redact_receipt_error(error),
            reported_by: PrincipalRef::new(agin.to_string(), PrincipalType::Agent),
            // WP-H producer: 从 result 提取已执行工具调用，填 typed tool_calls。
            tool_calls: tool_call_refs,
        };
        let auth_payload = runtime_hmac_payloads::record_runtime_receipt(
            &organization_id,
            task_id,
            agin,
            ack.status,
        );
        let auth = self.agent_auth(&auth_payload)?;
        let url = format!("{}/api/v1/runtime/receipts", self.session.endpoint.base_url);
        let request_id = Self::request_id("receipt", &[&ack.organization_id, task_id, agin]);
        self.http_post_with_auth_retry(&url, &ack, &auth, agin, &ack.organization_id, &request_id)
            .await?;
        self.persist_receipt_evidence(&PlatformReceiptEvidence::task(
            task_id,
            agin,
            ack.status,
            ack.result.clone(),
            ack.error.clone(),
            self.session.runtime_profile.clone(),
        ))?;

        Ok(())
    }

    pub fn ack_task(
        &mut self,
        task_id: &str,
        agin: &str,
        status: TaskAckStatus,
        result: Option<serde_json::Value>,
        error: Option<String>,
    ) -> Result<(), PlatformError> {
        if self.session.state != PlatformConnectionState::Authenticated {
            return Err(PlatformError::NotConnected);
        }

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| PlatformError::TaskPollFailed(e.to_string()))?;

        rt.block_on(self.ack_task_http(task_id, agin, status, result, error))
    }

    pub async fn ack_command_http(
        &mut self,
        command_id: &str,
        agin: &str,
        success: bool,
        result: Option<serde_json::Value>,
        error: Option<String>,
    ) -> Result<(), PlatformError> {
        if self.session.state != PlatformConnectionState::Authenticated {
            return Err(PlatformError::NotConnected);
        }
        self.validate_session_endpoint()?;

        let organization_id = self.session.organization_id.clone().ok_or_else(|| {
            PlatformError::CommandAckFailed(
                "organization_id missing from platform session".to_string(),
            )
        })?;
        let fleet_id = self.session.fleet_id.clone().ok_or_else(|| {
            PlatformError::CommandAckFailed("fleet_id missing from platform session".to_string())
        })?;
        let status = if success {
            RuntimeReceiptStatus::Completed
        } else {
            RuntimeReceiptStatus::Failed
        };
        let instance_id = self.session.instance_id.as_deref().unwrap_or(agin);
        let host_asset_profile = HostAssetProfile::collect(instance_id);
        let command_decision = result
            .as_ref()
            .and_then(|value| value.get("command_type"))
            .and_then(|value| value.as_str())
            .map(ControlledCommandPolicy::classify_for_runtime)
            .unwrap_or(ControlledCommandDecision::AllowLowRiskWithReceipt);
        let result = merge_runtime_evidence_result(
            result,
            &self.session.runtime_profile,
            &host_asset_profile,
            command_decision,
        );
        let tool_call_refs = extract_tool_call_refs(&result);
        let ack = RuntimeReceiptRequest {
            organization_id: organization_id.clone(),
            fleet_id: fleet_id.clone(),
            command_id: command_id.to_string(),
            agent_id: agin.to_string(),
            status,
            result,
            error: redact_receipt_error(error),
            reported_by: PrincipalRef::new(agin.to_string(), PrincipalType::Agent),
            // WP-H producer: 从 result 提取已执行工具调用，填 typed tool_calls。
            tool_calls: tool_call_refs,
        };
        let auth_payload = runtime_hmac_payloads::record_runtime_receipt(
            &organization_id,
            command_id,
            agin,
            ack.status,
        );
        let auth = self.agent_auth(&auth_payload)?;
        let url = format!("{}/api/v1/runtime/receipts", self.session.endpoint.base_url);
        let request_id = Self::request_id("receipt", &[&ack.organization_id, command_id, agin]);
        self.http_post_with_auth_retry(&url, &ack, &auth, agin, &ack.organization_id, &request_id)
            .await?;
        self.persist_receipt_evidence(&PlatformReceiptEvidence::task(
            command_id,
            agin,
            ack.status,
            ack.result.clone(),
            ack.error.clone(),
            self.session.runtime_profile.clone(),
        ))?;

        Ok(())
    }

    pub fn ack_command(
        &mut self,
        command_id: &str,
        agin: &str,
        success: bool,
        result: Option<serde_json::Value>,
        error: Option<String>,
    ) -> Result<(), PlatformError> {
        if self.session.state != PlatformConnectionState::Authenticated {
            return Err(PlatformError::NotConnected);
        }

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| PlatformError::CommandAckFailed(e.to_string()))?;

        rt.block_on(self.ack_command_http(command_id, agin, success, result, error))
    }

    pub async fn get_me_http(&self) -> Result<HashMap<String, serde_json::Value>, PlatformError> {
        if self.session.state != PlatformConnectionState::Authenticated {
            return Err(PlatformError::NotConnected);
        }
        self.validate_session_endpoint()?;

        let Some(organization_id) = self.session.organization_id.as_deref() else {
            return Err(PlatformError::AuthenticationFailed(
                "organization_id missing from platform session".to_string(),
            ));
        };
        let Some(agent_id) = self.session.agent_id.as_deref() else {
            return Err(PlatformError::AuthenticationFailed(
                "agent_id missing from platform session".to_string(),
            ));
        };
        let auth_payload = runtime_hmac_payloads::poll_runtime_commands(organization_id, agent_id);
        let auth = self.agent_auth(&auth_payload)?;
        let url = self.session.endpoint.me_url();
        let result = self
            .http_get_with_auth_retry(&url, &auth, agent_id, organization_id)
            .await?;

        let me: HashMap<String, serde_json::Value> =
            serde_json::from_value(result).map_err(|e| PlatformError::HttpFailed(e.to_string()))?;

        Ok(me)
    }

    pub fn get_me(&self) -> Result<HashMap<String, serde_json::Value>, PlatformError> {
        if self.session.state != PlatformConnectionState::Authenticated {
            return Err(PlatformError::NotConnected);
        }

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| PlatformError::HttpFailed(e.to_string()))?;

        rt.block_on(self.get_me_http())
    }

    pub async fn refresh_token_http(&mut self) -> Result<(), PlatformError> {
        self.validate_session_endpoint()?;
        let refresh_token = self
            .session
            .refresh_token
            .as_ref()
            .ok_or(PlatformError::TokenExpired)?;

        let url = format!("{}/refresh", self.session.endpoint.auth_endpoint);
        let body = serde_json::json!({ "refresh_token": refresh_token });
        let result = self.http_post(&url, &body, None).await?;

        if let Some(token) = result.get("token").and_then(|v| v.as_str()) {
            self.session.token = Some(token.to_string());
        }
        if let Some(rt) = result.get("refresh_token").and_then(|v| v.as_str()) {
            self.session.refresh_token = Some(rt.to_string());
        }

        self.save_session()?;
        Ok(())
    }

    pub fn disconnect(&mut self) -> Result<(), PlatformError> {
        self.session.state = PlatformConnectionState::Disconnected;
        self.session.token = None;
        self.session.refresh_token = None;
        self.session.connected_at = None;
        self.session.last_heartbeat_at = None;
        self.save_session()?;
        Ok(())
    }

    async fn http_get(
        &self,
        url: &str,
        token: Option<&str>,
    ) -> Result<serde_json::Value, PlatformError> {
        let mut request = self.http_client.get(url);
        if let Some(t) = token {
            request = request.bearer_auth(t);
        }
        request = request.header("X-Client", "agentx/0.1.0");

        Self::send_json_request(request).await
    }

    async fn http_get_with_auth(
        &self,
        url: &str,
        auth: &AgentAuthHeaders,
        agent_id: &str,
        organization_id: &str,
    ) -> Result<serde_json::Value, PlatformError> {
        let request = self
            .http_client
            .get(url)
            .header("X-Client", "agentx/0.1.0")
            .header(
                headers::REQUEST_ID,
                Self::request_id("get", &[url, agent_id, organization_id]),
            )
            .header(headers::PRINCIPAL_ID, agent_id)
            .header(headers::PRINCIPAL_TYPE, "agent")
            .header(headers::TENANT_ID, organization_id)
            .header(headers::ACTOR_SOURCE, "agentx")
            .header(headers::AGENT_API_KEY, &auth.api_key)
            .header(headers::AGENT_TIMESTAMP, &auth.timestamp)
            .header(headers::AGENT_SIGNATURE, &auth.signature);
        Self::send_json_request(request).await
    }

    async fn http_get_with_auth_retry(
        &self,
        url: &str,
        auth: &AgentAuthHeaders,
        agent_id: &str,
        organization_id: &str,
    ) -> Result<serde_json::Value, PlatformError> {
        let mut attempt: u32 = 0;
        loop {
            match self
                .http_get_with_auth(url, auth, agent_id, organization_id)
                .await
            {
                Ok(v) => return Ok(v),
                Err(PlatformError::RateLimited(secs)) => {
                    if let Some(delay) = self.retry_strategy.compute_delay(attempt) {
                        attempt += 1;
                        tokio::time::sleep(delay.max(Duration::from_secs(secs))).await;
                    } else {
                        return Err(PlatformError::MaxRetriesExceeded(
                            attempt,
                            self.max_retries(),
                        ));
                    }
                }
                Err(e) => {
                    if let Some(delay) = self.retry_strategy.compute_delay(attempt) {
                        attempt += 1;
                        tokio::time::sleep(delay).await;
                    } else {
                        return Err(e);
                    }
                }
            }
        }
    }

    async fn http_post(
        &self,
        url: &str,
        body: &impl Serialize,
        token: Option<&str>,
    ) -> Result<serde_json::Value, PlatformError> {
        let mut request = self.http_client.post(url);
        if let Some(t) = token {
            request = request.bearer_auth(t);
        }
        request = request
            .header("X-Client", "agentx/0.1.0")
            .header("Content-Type", "application/json")
            .json(body);

        Self::send_json_request(request).await
    }

    async fn send_json_request(
        request: reqwest::RequestBuilder,
    ) -> Result<serde_json::Value, PlatformError> {
        let response = request
            .send()
            .await
            .map_err(|e| PlatformError::HttpFailed(e.to_string()))?;

        let status = response.status();
        if status.as_u16() == 429 {
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse().ok())
                .unwrap_or(60);
            return Err(PlatformError::RateLimited(retry_after));
        }

        let body = response
            .text()
            .await
            .map_err(|e| PlatformError::HttpFailed(e.to_string()))?;

        if !status.is_success() {
            return Err(PlatformError::HttpError {
                status: status.as_u16(),
                body,
            });
        }

        serde_json::from_str(&body).map_err(|e| PlatformError::HttpFailed(e.to_string()))
    }

    async fn http_post_with_auth_with_request_id(
        &self,
        url: &str,
        body: &impl Serialize,
        auth: &AgentAuthHeaders,
        agent_id: &str,
        organization_id: &str,
        request_id: &str,
    ) -> Result<serde_json::Value, PlatformError> {
        let request = self
            .http_client
            .post(url)
            .header("X-Client", "agentx/0.1.0")
            .header("Content-Type", "application/json")
            .header(headers::REQUEST_ID, request_id)
            .header(headers::PRINCIPAL_ID, agent_id)
            .header(headers::PRINCIPAL_TYPE, "agent")
            .header(headers::TENANT_ID, organization_id)
            .header(headers::ACTOR_SOURCE, "agentx")
            .header(headers::AGENT_API_KEY, &auth.api_key)
            .header(headers::AGENT_TIMESTAMP, &auth.timestamp)
            .header(headers::AGENT_SIGNATURE, &auth.signature)
            .json(body);
        Self::send_json_request(request).await
    }

    async fn http_post_with_auth_retry(
        &self,
        url: &str,
        body: &impl Serialize,
        auth: &AgentAuthHeaders,
        agent_id: &str,
        organization_id: &str,
        request_id: &str,
    ) -> Result<serde_json::Value, PlatformError> {
        let mut attempt: u32 = 0;
        loop {
            match self
                .http_post_with_auth_with_request_id(
                    url,
                    body,
                    auth,
                    agent_id,
                    organization_id,
                    request_id,
                )
                .await
            {
                Ok(v) => return Ok(v),
                Err(PlatformError::RateLimited(secs)) => {
                    if let Some(delay) = self.retry_strategy.compute_delay(attempt) {
                        attempt += 1;
                        tokio::time::sleep(delay.max(Duration::from_secs(secs))).await;
                    } else {
                        return Err(PlatformError::MaxRetriesExceeded(
                            attempt,
                            self.max_retries(),
                        ));
                    }
                }
                Err(e) => {
                    if let Some(delay) = self.retry_strategy.compute_delay(attempt) {
                        attempt += 1;
                        tokio::time::sleep(delay).await;
                    } else {
                        return Err(e);
                    }
                }
            }
        }
    }

    fn max_retries(&self) -> u32 {
        match self.retry_strategy {
            RetryStrategy::None => 0,
            RetryStrategy::Fixed { max_retries, .. } => max_retries,
            RetryStrategy::ExponentialBackoff { max_retries, .. } => max_retries,
        }
    }

    fn session_path(&self) -> PathBuf {
        self.storage_path.join("platform_session.json")
    }

    fn session_tokens_sidecar_path(&self) -> PathBuf {
        self.storage_path.join("platform_session_tokens.json")
    }

    fn validate_session_endpoint(&self) -> Result<(), PlatformError> {
        validate_platform_endpoint(&self.session.endpoint)
    }

    fn validate_persistable_session_endpoint(&self) -> Result<(), PlatformError> {
        if self.session.state == PlatformConnectionState::Disconnected
            && self.session.endpoint.base_url.trim().is_empty()
        {
            return Ok(());
        }
        self.validate_session_endpoint()
    }

    /// session tokens (token/refresh_token) 以 0600 明文 JSON sidecar 持久化。
    /// 写侧：把 token/refresh_token 从 session 字段取走后写入 sidecar，
    /// session JSON 本体不再含 token 明文（仅 state/endpoint/org/fleet 等元数据）。
    fn persist_session_tokens_to_sidecar(
        &self,
        session: &mut PlatformSession,
    ) -> Result<(), PlatformError> {
        let sidecar_path = self.session_tokens_sidecar_path();
        let Some(token) = session.token.take() else {
            session.refresh_token = None;
            // 无 token 时清除已有 sidecar（忽略不存在错误）
            let _ = std::fs::remove_file(&sidecar_path);
            return Ok(());
        };
        let refresh_token = session.refresh_token.take();
        let payload = serde_json::json!({
            "token": token,
            "refresh_token": refresh_token,
            "credential_ref": session.credential_ref,
            "stored_at": Utc::now(),
        });
        let json = serde_json::to_string_pretty(&payload)?;
        if let Some(parent) = sidecar_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&sidecar_path)
            .and_then(|mut f| f.write_all(json.as_bytes()))
            .map_err(PlatformError::Io)?;
        Ok(())
    }

    /// 读 0600 明文 sidecar，恢复 session.token / refresh_token / credential_ref。
    fn restore_session_tokens_from_sidecar(&mut self) -> Result<(), PlatformError> {
        let sidecar_path = self.session_tokens_sidecar_path();
        if !sidecar_path.exists() {
            return Ok(());
        }
        let raw = std::fs::read_to_string(&sidecar_path)?;
        let token_data: serde_json::Value = serde_json::from_str(&raw)?;
        self.session.token = token_data
            .get("token")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        self.session.refresh_token = token_data
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        if self.session.credential_ref.is_none() {
            self.session.credential_ref = token_data
                .get("credential_ref")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
        }
        Ok(())
    }

    pub fn save_session(&self) -> Result<(), PlatformError> {
        self.validate_persistable_session_endpoint()?;
        std::fs::create_dir_all(&self.storage_path)?;
        let mut session = self.session.clone();
        self.persist_session_tokens_to_sidecar(&mut session)?;
        let data = serde_json::to_string_pretty(&session)?;
        // M-1(lead review):0600 创建,session.json 含 credential_ref/org/fleet/endpoint,同机不可读。
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .write(true).create(true).truncate(true).mode(0o600)
            .open(self.session_path())
            .and_then(|mut f| f.write_all(data.as_bytes()))
            .map_err(PlatformError::Io)?;
        Ok(())
    }

    pub fn load_session(&mut self) -> Result<(), PlatformError> {
        let path = self.session_path();
        if path.exists() {
            let data = std::fs::read_to_string(&path)?;
            let session: PlatformSession = serde_json::from_str(&data)?;
            if session.state != PlatformConnectionState::Disconnected
                || !session.endpoint.base_url.trim().is_empty()
            {
                validate_platform_endpoint(&session.endpoint)?;
            }
            self.session = session;
            self.restore_session_tokens_from_sidecar()?;
        }
        Ok(())
    }

}


#[cfg(test)]
#[path = "platform_tests.rs"]
mod tests;
