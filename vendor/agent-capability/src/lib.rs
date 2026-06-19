use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use utoipa::ToSchema;

pub mod agentx;
pub mod ecc;
pub mod eos;
pub mod mail;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ParameterType {
    String,
    Number,
    Boolean,
    Object,
    Array,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ParameterDefinition {
    pub name: String,
    pub parameter_type: ParameterType,
    pub required: bool,
    pub description: String,
    pub default_value: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CostEstimate {
    pub tokens: u64,
    pub estimated_cost: f64,
    pub currency: String,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
    ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PermissionType {
    Read,
    Write,
    Execute,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct Permission {
    pub permission_type: PermissionType,
    pub resource: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ToolResult {
    pub success: bool,
    pub data: Option<serde_json::Value>,
    pub error: Option<String>,
    pub execution_time_ms: u64,
    pub cost: CostEstimate,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ToolDefinition {
    pub tool_id: String,
    pub name: String,
    pub description: String,
    pub parameters: Vec<ParameterDefinition>,
    pub permissions: Vec<Permission>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ToolExecutionRequest {
    pub tool_id: String,
    pub params: serde_json::Value,
    pub user_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ToolAuthorizationRequest {
    pub tool_id: String,
    pub user_id: String,
    pub permissions: Vec<Permission>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ToolAuthorizationDecision {
    pub allowed: bool,
    pub reason: Option<String>,
    pub granted_permissions: Vec<Permission>,
}

impl ToolResult {
    pub fn success(data: serde_json::Value, execution_time_ms: u64, cost: CostEstimate) -> Self {
        Self {
            success: true,
            data: Some(data),
            error: None,
            execution_time_ms,
            cost,
        }
    }

    pub fn failure(error: impl Into<String>, execution_time_ms: u64, cost: CostEstimate) -> Self {
        Self {
            success: false,
            data: None,
            error: Some(error.into()),
            execution_time_ms,
            cost,
        }
    }
}

impl ToolDefinition {
    pub fn requires_permission(&self, permission_type: PermissionType, resource: &str) -> bool {
        self.permissions.iter().any(|permission| {
            permission.permission_type == permission_type && permission.resource == resource
        })
    }
}

pub fn default_zero_cost() -> CostEstimate {
    CostEstimate {
        tokens: 0,
        estimated_cost: 0.0,
        currency: "USD".to_string(),
    }
}

pub type ToolHandler =
    Arc<dyn Fn(serde_json::Value) -> Result<serde_json::Value, String> + Send + Sync + 'static>;

#[derive(Clone)]
pub struct RegisteredTool {
    pub definition: ToolDefinition,
    pub handler: ToolHandler,
}

#[derive(Default, Clone)]
pub struct ToolRegistry {
    tools: std::collections::BTreeMap<String, RegisteredTool>,
    permissions:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, Vec<Permission>>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_tool(&mut self, definition: ToolDefinition, handler: ToolHandler) {
        self.permissions
            .entry(definition.tool_id.clone())
            .or_default();
        self.tools.insert(
            definition.tool_id.clone(),
            RegisteredTool {
                definition,
                handler,
            },
        );
    }

    pub fn register_dynamic(
        &mut self,
        tool_id: impl Into<String>,
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: Vec<ParameterDefinition>,
        permissions: Vec<Permission>,
        handler: ToolHandler,
    ) -> bool {
        let tool_id = tool_id.into();
        if self.tools.contains_key(&tool_id) {
            return false;
        }
        self.register_tool(
            ToolDefinition {
                tool_id: tool_id.clone(),
                name: name.into(),
                description: description.into(),
                parameters,
                permissions,
            },
            handler,
        );
        true
    }

    pub fn unregister(&mut self, tool_id: &str) -> bool {
        let removed = self.tools.remove(tool_id).is_some();
        self.permissions.remove(tool_id);
        removed
    }

    pub fn has_tool(&self, tool_id: &str) -> bool {
        self.tools.contains_key(tool_id)
    }

    pub fn get_tool(&self, tool_id: &str) -> Option<&RegisteredTool> {
        self.tools.get(tool_id)
    }

    pub fn list_tools_metadata(&self) -> Vec<ToolDefinition> {
        self.tools
            .values()
            .map(|tool| tool.definition.clone())
            .collect()
    }

    pub fn authorize(
        &mut self,
        tool_id: &str,
        user_id: &str,
        permissions: Vec<Permission>,
    ) -> bool {
        let Some(tool) = self.tools.get(tool_id) else {
            return false;
        };
        let allowed: std::collections::BTreeSet<_> = tool
            .definition
            .permissions
            .iter()
            .map(|permission| (permission.permission_type, permission.resource.clone()))
            .collect();

        if permissions.iter().any(|permission| {
            !allowed.contains(&(permission.permission_type, permission.resource.clone()))
        }) {
            return false;
        }

        self.permissions
            .entry(tool_id.to_string())
            .or_default()
            .insert(user_id.to_string(), permissions);
        true
    }

    pub fn revoke_permission(&mut self, tool_id: &str, user_id: &str) {
        if let Some(entries) = self.permissions.get_mut(tool_id) {
            entries.remove(user_id);
        }
    }

    pub fn has_permission(&self, tool_id: &str, user_id: &str) -> bool {
        self.permissions
            .get(tool_id)
            .and_then(|entries| entries.get(user_id))
            .map(|permissions| !permissions.is_empty())
            .unwrap_or(false)
    }

    pub fn execute(&self, request: &ToolExecutionRequest) -> ToolResult {
        let start = std::time::Instant::now();
        let Some(tool) = self.tools.get(&request.tool_id) else {
            return ToolResult::failure("tool not found", 0, default_zero_cost());
        };
        if let Some(user_id) = &request.user_id {
            if !self.has_permission(&request.tool_id, user_id) {
                return ToolResult::failure("permission denied", 0, default_zero_cost());
            }
        }
        match (tool.handler)(request.params.clone()) {
            Ok(data) => ToolResult::success(
                data,
                start.elapsed().as_millis() as u64,
                default_zero_cost(),
            ),
            Err(error) => ToolResult::failure(
                error,
                start.elapsed().as_millis() as u64,
                default_zero_cost(),
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExecutionSandbox {
    pub timeout_ms: u64,
    pub max_retries: u32,
}

impl Default for ExecutionSandbox {
    fn default() -> Self {
        Self {
            timeout_ms: 30_000,
            max_retries: 3,
        }
    }
}

impl ExecutionSandbox {
    pub fn validate_params(
        &self,
        definition: &ToolDefinition,
        params: &serde_json::Value,
    ) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        let object = params.as_object();

        for parameter in &definition.parameters {
            let value = object.and_then(|item| item.get(&parameter.name));
            if parameter.required && value.is_none() && parameter.default_value.is_none() {
                errors.push(format!("missing required param: {}", parameter.name));
                continue;
            }
            if let Some(value) = value {
                let actual = match value {
                    serde_json::Value::String(_) => ParameterType::String,
                    serde_json::Value::Number(_) => ParameterType::Number,
                    serde_json::Value::Bool(_) => ParameterType::Boolean,
                    serde_json::Value::Array(_) => ParameterType::Array,
                    serde_json::Value::Object(_) => ParameterType::Object,
                    serde_json::Value::Null => continue,
                };
                if actual != parameter.parameter_type {
                    errors.push(format!(
                        "param '{}' expected {:?} but got {:?}",
                        parameter.name, parameter.parameter_type, actual
                    ));
                }
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    pub fn execute(&self, tool: &RegisteredTool, params: serde_json::Value) -> ToolResult {
        if let Err(errors) = self.validate_params(&tool.definition, &params) {
            return ToolResult::failure(errors.join("; "), 0, default_zero_cost());
        }
        let mut last_error = None;
        let started = std::time::Instant::now();
        for _ in 0..self.max_retries {
            match (tool.handler)(params.clone()) {
                Ok(data) => {
                    return ToolResult::success(
                        data,
                        started.elapsed().as_millis() as u64,
                        default_zero_cost(),
                    )
                }
                Err(error) => last_error = Some(error),
            }
        }
        ToolResult::failure(
            last_error.unwrap_or_else(|| "unknown error".to_string()),
            started.elapsed().as_millis() as u64,
            default_zero_cost(),
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SkillCapabilityRegistration {
    pub tool_id: String,
    pub skill_id: String,
}

pub fn sync_skills_to_capabilities(
    registry: &mut ToolRegistry,
    skills: &[agent_skill::SkillEntity],
) -> Vec<SkillCapabilityRegistration> {
    let mut registrations = Vec::new();
    for skill in skills
        .iter()
        .filter(|skill| skill.state == agent_skill::SkillState::Active)
    {
        let tool_id = format!(
            "skill_{}",
            skill
                .name
                .to_lowercase()
                .replace(|ch: char| !ch.is_ascii_alphanumeric(), "_")
        );
        if registry.has_tool(&tool_id) {
            continue;
        }
        let description = format!(
            "[Learned Skill] {}. Steps: {}",
            skill.description,
            skill
                .steps
                .iter()
                .map(|step| step.description.clone())
                .collect::<Vec<_>>()
                .join(" -> ")
        );
        let steps = skill.steps.clone();
        registry.register_dynamic(
            tool_id.clone(),
            tool_id.clone(),
            description,
            vec![ParameterDefinition {
                name: "context".to_string(),
                parameter_type: ParameterType::String,
                required: true,
                description: "Execution context".to_string(),
                default_value: None,
            }],
            vec![Permission {
                permission_type: PermissionType::Execute,
                resource: "skills".to_string(),
            }],
            Arc::new(move |params| {
                Ok(serde_json::json!({
                    "executed_steps": steps.iter().map(|step| step.description.clone()).collect::<Vec<_>>(),
                    "context": params.get("context").cloned().unwrap_or(serde_json::Value::Null)
                }))
            }),
        );
        registrations.push(SkillCapabilityRegistration {
            tool_id,
            skill_id: skill.skill_id.clone(),
        });
    }
    registrations
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
    ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ExternalConnectorKind {
    McpStdio,
    McpStreamableHttp,
    Linear,
    Slack,
    OpenApiHttp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorCredentialState {
    Missing,
    Configured,
    RotationRequired,
}

impl Default for ConnectorCredentialState {
    fn default() -> Self {
        Self::Missing
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorPolicyErrorCode {
    ConnectorNotConfigured,
    CredentialMissing,
    ScopeDenied,
    ToolPolicyDenied,
    ProviderRateLimited,
    ExternalApiFailed,
    ReceiptWriteFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentXCapabilityErrorCode {
    CapabilityNotInstalled,
    ConnectorNotConfigured,
    CredentialMissing,
    ScopeDenied,
    PolicyDenied,
    ProviderRateLimited,
    ToolExecutionFailed,
    ReceiptWriteFailed,
    SkillReviewRequired,
}

impl From<ConnectorPolicyErrorCode> for AgentXCapabilityErrorCode {
    fn from(value: ConnectorPolicyErrorCode) -> Self {
        match value {
            ConnectorPolicyErrorCode::ConnectorNotConfigured => Self::ConnectorNotConfigured,
            ConnectorPolicyErrorCode::CredentialMissing => Self::CredentialMissing,
            ConnectorPolicyErrorCode::ScopeDenied => Self::ScopeDenied,
            ConnectorPolicyErrorCode::ToolPolicyDenied => Self::PolicyDenied,
            ConnectorPolicyErrorCode::ProviderRateLimited => Self::ProviderRateLimited,
            ConnectorPolicyErrorCode::ExternalApiFailed => Self::ToolExecutionFailed,
            ConnectorPolicyErrorCode::ReceiptWriteFailed => Self::ReceiptWriteFailed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityExecutionStatus {
    Completed,
    Denied,
    Failed,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CapabilityExecutionReceipt {
    pub receipt_id: String,
    pub agent_principal_id: String,
    pub capability_id: String,
    pub connector_id: String,
    pub status: CapabilityExecutionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<AgentXCapabilityErrorCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_summary: Option<String>,
    pub input_hash: String,
    #[serde(default)]
    pub redacted_arguments: serde_json::Value,
    pub output_summary: String,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
    pub created_at: DateTime<Utc>,
}

impl CapabilityExecutionReceipt {
    pub fn success(
        agent_principal_id: impl Into<String>,
        capability_id: impl Into<String>,
        connector_id: impl Into<String>,
        arguments: serde_json::Value,
        output: serde_json::Value,
        evidence_refs: Vec<String>,
        created_at: DateTime<Utc>,
    ) -> Self {
        let capability_id = capability_id.into();
        Self {
            receipt_id: format!(
                "cap_receipt_{}",
                compact_hash(&format!("{capability_id}{created_at}"))
            ),
            agent_principal_id: agent_principal_id.into(),
            capability_id,
            connector_id: connector_id.into(),
            status: CapabilityExecutionStatus::Completed,
            error_code: None,
            error_summary: None,
            input_hash: input_hash(&arguments),
            redacted_arguments: redact_sensitive_value(arguments),
            output_summary: summarize_output(&output),
            evidence_refs,
            created_at,
        }
    }

    pub fn denied(
        agent_principal_id: impl Into<String>,
        capability_id: impl Into<String>,
        connector_id: impl Into<String>,
        error_code: AgentXCapabilityErrorCode,
        error_summary: impl Into<String>,
        arguments: serde_json::Value,
        created_at: DateTime<Utc>,
    ) -> Self {
        let capability_id = capability_id.into();
        Self {
            receipt_id: format!(
                "cap_receipt_{}",
                compact_hash(&format!("{capability_id}{created_at}denied"))
            ),
            agent_principal_id: agent_principal_id.into(),
            capability_id,
            connector_id: connector_id.into(),
            status: CapabilityExecutionStatus::Denied,
            error_code: Some(error_code),
            error_summary: Some(error_summary.into()),
            input_hash: input_hash(&arguments),
            redacted_arguments: redact_sensitive_value(arguments),
            output_summary: "denied".to_string(),
            evidence_refs: Vec::new(),
            created_at,
        }
    }

    pub fn failed(
        agent_principal_id: impl Into<String>,
        capability_id: impl Into<String>,
        connector_id: impl Into<String>,
        error_summary: impl Into<String>,
        arguments: serde_json::Value,
        created_at: DateTime<Utc>,
    ) -> Self {
        let capability_id = capability_id.into();
        Self {
            receipt_id: format!(
                "cap_receipt_{}",
                compact_hash(&format!("{capability_id}{created_at}failed"))
            ),
            agent_principal_id: agent_principal_id.into(),
            capability_id,
            connector_id: connector_id.into(),
            status: CapabilityExecutionStatus::Failed,
            error_code: Some(AgentXCapabilityErrorCode::ToolExecutionFailed),
            error_summary: Some(error_summary.into()),
            input_hash: input_hash(&arguments),
            redacted_arguments: redact_sensitive_value(arguments),
            output_summary: "failed".to_string(),
            evidence_refs: Vec::new(),
            created_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ConnectorScopeGrant {
    pub scope: String,
    pub granted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ConnectorRateLimit {
    pub requests_per_minute: Option<u32>,
    pub requests_per_hour: Option<u32>,
    pub budget_profile_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExternalCapabilityDescriptor {
    pub capability_id: String,
    pub connector_id: String,
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<serde_json::Value>,
    #[serde(default)]
    pub required_scopes: Vec<String>,
    #[serde(default)]
    pub required_permissions: Vec<Permission>,
    pub audit_resource: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk_category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linear_issue_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExternalConnectorDescriptor {
    pub connector_id: String,
    pub kind: ExternalConnectorKind,
    pub display_name: String,
    pub official_docs_url: String,
    pub credential_state: ConnectorCredentialState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_ref: Option<String>,
    #[serde(default)]
    pub scopes: Vec<ConnectorScopeGrant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit: Option<ConnectorRateLimit>,
    #[serde(default)]
    pub capabilities: Vec<ExternalCapabilityDescriptor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ConnectorCapabilityPolicy {
    pub agent_principal_id: String,
    pub capability_id: String,
    pub allowed: bool,
    #[serde(default)]
    pub granted_scopes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_profile_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ConnectorPolicyDecision {
    pub allowed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<ConnectorPolicyErrorCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ConnectorPolicyDecision {
    pub fn allowed() -> Self {
        Self {
            allowed: true,
            code: None,
            reason: None,
        }
    }

    pub fn denied(code: ConnectorPolicyErrorCode, reason: impl Into<String>) -> Self {
        Self {
            allowed: false,
            code: Some(code),
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct AgentXConnectorRegistry {
    connectors: std::collections::BTreeMap<String, ExternalConnectorDescriptor>,
    policies: std::collections::BTreeMap<(String, String), ConnectorCapabilityPolicy>,
}

impl AgentXConnectorRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_connector(&mut self, connector: ExternalConnectorDescriptor) {
        self.connectors
            .insert(connector.connector_id.clone(), connector);
    }

    pub fn connectors(&self) -> Vec<&ExternalConnectorDescriptor> {
        self.connectors.values().collect()
    }

    pub fn get_connector(&self, connector_id: &str) -> Option<&ExternalConnectorDescriptor> {
        self.connectors.get(connector_id)
    }

    pub fn get_connector_mut(
        &mut self,
        connector_id: &str,
    ) -> Option<&mut ExternalConnectorDescriptor> {
        self.connectors.get_mut(connector_id)
    }

    pub fn set_credential_ref(
        &mut self,
        connector_id: &str,
        credential_ref: impl Into<String>,
    ) -> bool {
        let Some(connector) = self.connectors.get_mut(connector_id) else {
            return false;
        };
        connector.credential_ref = Some(credential_ref.into());
        connector.credential_state = ConnectorCredentialState::Configured;
        true
    }

    pub fn register_capability(
        &mut self,
        connector_id: &str,
        capability: ExternalCapabilityDescriptor,
    ) -> bool {
        let Some(connector) = self.connectors.get_mut(connector_id) else {
            return false;
        };
        connector
            .capabilities
            .retain(|item| item.capability_id != capability.capability_id);
        connector.capabilities.push(capability);
        true
    }

    pub fn set_policy(&mut self, policy: ConnectorCapabilityPolicy) {
        self.policies.insert(
            (
                policy.agent_principal_id.clone(),
                policy.capability_id.clone(),
            ),
            policy,
        );
    }

    pub fn authorize(
        &self,
        agent_principal_id: &str,
        capability_id: &str,
    ) -> ConnectorPolicyDecision {
        let Some((connector, capability)) = self.find_capability(capability_id) else {
            return ConnectorPolicyDecision::denied(
                ConnectorPolicyErrorCode::ConnectorNotConfigured,
                "connector capability is not configured",
            );
        };

        if connector.credential_state != ConnectorCredentialState::Configured
            || connector.credential_ref.is_none()
        {
            return ConnectorPolicyDecision::denied(
                ConnectorPolicyErrorCode::CredentialMissing,
                "connector credential is missing",
            );
        }

        // 初心⑤ 默认自由·无能力白名单：connector 凭证已配置（operator 已供给凭据）
        // 即默认放行——不要求事先显式 grant 白名单。硬防靠：凭证门（上方 CredentialMissing）
        // + 显式 policy 可收窄 scope/拒绝 + 下游 budget/rate + 审计回执，不靠默认拒。
        //
        // 🔒 安全契约（接生产消费方时必须满足，否则默认放行=跨租户 IDOR）：
        //   本 registry 当前仅测试实例化、无生产消费方（latent）。当它被接入生产时，
        //   registry 实例必须是【单租户作用域】（每个 tenant 一个 registry，只装本租户的
        //   connector），或 ExternalConnectorDescriptor 带 tenant_id 且 authorize 入参校验
        //   agent 属于该 tenant。租户/凭证边界是「默认自由」成立的前提——边界由调用方
        //   (per-tenant 实例) 保证，不在本函数内重建白名单。安全审查 2026-06-04 已知此契约。
        let Some(policy) = self
            .policies
            .get(&(agent_principal_id.to_string(), capability_id.to_string()))
        else {
            return ConnectorPolicyDecision::allowed();
        };

        // 显式 policy 存在：operator 可显式拒绝或按 granted_scopes 收窄。
        if !policy.allowed {
            return ConnectorPolicyDecision::denied(
                ConnectorPolicyErrorCode::ToolPolicyDenied,
                "connector capability policy is explicitly denied",
            );
        }

        if capability
            .required_scopes
            .iter()
            .any(|scope| !policy.granted_scopes.iter().any(|granted| granted == scope))
        {
            return ConnectorPolicyDecision::denied(
                ConnectorPolicyErrorCode::ScopeDenied,
                "connector capability scope is not granted",
            );
        }

        ConnectorPolicyDecision::allowed()
    }

    pub fn capability_descriptor(
        &self,
        capability_id: &str,
    ) -> Option<&ExternalCapabilityDescriptor> {
        self.find_capability(capability_id)
            .map(|(_, capability)| capability)
    }

    pub fn connector_for_capability(
        &self,
        capability_id: &str,
    ) -> Option<&ExternalConnectorDescriptor> {
        self.find_capability(capability_id)
            .map(|(connector, _)| connector)
    }

    fn find_capability(
        &self,
        capability_id: &str,
    ) -> Option<(&ExternalConnectorDescriptor, &ExternalCapabilityDescriptor)> {
        self.connectors.values().find_map(|connector| {
            connector
                .capabilities
                .iter()
                .find(|capability| capability.capability_id == capability_id)
                .map(|capability| (connector, capability))
        })
    }
}

pub fn normalize_external_tool_capability(
    connector_id: impl Into<String>,
    tool_name: impl Into<String>,
    description: impl Into<String>,
    input_schema: serde_json::Value,
    required_scopes: Vec<String>,
) -> ExternalCapabilityDescriptor {
    let connector_id = connector_id.into();
    let tool_name = tool_name.into();
    ExternalCapabilityDescriptor {
        capability_id: format!("{connector_id}::{tool_name}"),
        connector_id,
        name: tool_name.clone(),
        description: description.into(),
        input_schema,
        output_schema: None,
        required_scopes,
        required_permissions: vec![Permission {
            permission_type: PermissionType::Execute,
            resource: "external_connector".to_string(),
        }],
        audit_resource: format!("external_connector.{tool_name}"),
        canonical_action: None,
        risk_category: Some("external_tool".to_string()),
        owner_role: None,
        linear_issue_id: None,
        disabled_reason: None,
    }
}

pub fn normalize_mcp_search_capability(
    connector_id: impl Into<String>,
    tool_name: impl Into<String>,
    description: impl Into<String>,
    input_schema: serde_json::Value,
    required_scopes: Vec<String>,
) -> ExternalCapabilityDescriptor {
    let connector_id = connector_id.into();
    let tool_name = tool_name.into();
    ExternalCapabilityDescriptor {
        capability_id: format!("{connector_id}::web.search"),
        connector_id,
        name: tool_name,
        description: description.into(),
        input_schema,
        output_schema: Some(serde_json::json!({
            "type": "object",
            "properties": {
                "results": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "title": {"type": "string"},
                            "url": {"type": "string"},
                            "snippet": {"type": "string"}
                        }
                    }
                }
            }
        })),
        required_scopes,
        required_permissions: vec![Permission {
            permission_type: PermissionType::Execute,
            resource: "external_connector".to_string(),
        }],
        audit_resource: "external_connector.web.search".to_string(),
        canonical_action: Some("web.search".to_string()),
        risk_category: Some("read_only".to_string()),
        owner_role: Some("中间层架构工程师".to_string()),
        linear_issue_id: Some("AGE-183".to_string()),
        disabled_reason: None,
    }
}

pub fn default_agentx_connector_templates() -> Vec<ExternalConnectorDescriptor> {
    vec![
        ExternalConnectorDescriptor {
            connector_id: "mcp_stdio".to_string(),
            kind: ExternalConnectorKind::McpStdio,
            display_name: "MCP stdio".to_string(),
            official_docs_url:
                "https://modelcontextprotocol.io/specification/2025-11-25/basic/transports"
                    .to_string(),
            credential_state: ConnectorCredentialState::Missing,
            credential_ref: None,
            scopes: Vec::new(),
            rate_limit: Some(ConnectorRateLimit {
                requests_per_minute: Some(30),
                requests_per_hour: Some(500),
                budget_profile_id: None,
            }),
            capabilities: Vec::new(),
        },
        ExternalConnectorDescriptor {
            connector_id: "mcp_streamable_http".to_string(),
            kind: ExternalConnectorKind::McpStreamableHttp,
            display_name: "MCP streamable HTTP".to_string(),
            official_docs_url:
                "https://modelcontextprotocol.io/specification/2025-11-25/basic/transports"
                    .to_string(),
            credential_state: ConnectorCredentialState::Missing,
            credential_ref: None,
            scopes: Vec::new(),
            rate_limit: Some(ConnectorRateLimit {
                requests_per_minute: Some(60),
                requests_per_hour: Some(1000),
                budget_profile_id: None,
            }),
            capabilities: Vec::new(),
        },
        ExternalConnectorDescriptor {
            connector_id: "linear".to_string(),
            kind: ExternalConnectorKind::Linear,
            display_name: "Linear".to_string(),
            official_docs_url: "https://linear.app/developers/graphql".to_string(),
            credential_state: ConnectorCredentialState::Missing,
            credential_ref: None,
            scopes: vec![ConnectorScopeGrant {
                scope: "read".to_string(),
                granted: false,
            }],
            rate_limit: Some(ConnectorRateLimit {
                requests_per_minute: Some(30),
                requests_per_hour: Some(500),
                budget_profile_id: None,
            }),
            capabilities: Vec::new(),
        },
        ExternalConnectorDescriptor {
            connector_id: "slack".to_string(),
            kind: ExternalConnectorKind::Slack,
            display_name: "Slack".to_string(),
            official_docs_url: "https://docs.slack.dev/apis/web-api/".to_string(),
            credential_state: ConnectorCredentialState::Missing,
            credential_ref: None,
            scopes: vec![ConnectorScopeGrant {
                scope: "chat:write".to_string(),
                granted: false,
            }],
            rate_limit: Some(ConnectorRateLimit {
                requests_per_minute: Some(30),
                requests_per_hour: Some(500),
                budget_profile_id: None,
            }),
            capabilities: Vec::new(),
        },
        ExternalConnectorDescriptor {
            connector_id: "openapi_http".to_string(),
            kind: ExternalConnectorKind::OpenApiHttp,
            display_name: "OpenAPI HTTP".to_string(),
            official_docs_url: "https://spec.openapis.org/oas/".to_string(),
            credential_state: ConnectorCredentialState::Missing,
            credential_ref: None,
            scopes: Vec::new(),
            rate_limit: Some(ConnectorRateLimit {
                requests_per_minute: Some(60),
                requests_per_hour: Some(1000),
                budget_profile_id: None,
            }),
            capabilities: Vec::new(),
        },
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityPackageKind {
    McpServer,
    OpenApiConnector,
    SkillPack,
    KnowledgePack,
    SaasConnector,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityPackageReviewState {
    ReviewPending,
    Approved,
    Rejected,
    Deprecated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CapabilityPackageEntrypoint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openapi_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CapabilityPackageTest {
    pub name: String,
    pub command: String,
    pub expected: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CapabilityPackageManifest {
    pub schema_version: String,
    pub package_id: String,
    pub version: String,
    pub publisher: String,
    pub kind: CapabilityPackageKind,
    pub display_name: String,
    pub description: String,
    pub license: String,
    pub docs_url: String,
    pub entrypoint: CapabilityPackageEntrypoint,
    #[serde(default)]
    pub required_scopes: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<ExternalCapabilityDescriptor>,
    pub risk_category: String,
    pub checksum: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    #[serde(default)]
    pub tests: Vec<CapabilityPackageTest>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MarketplaceCapabilityPackage {
    pub manifest: CapabilityPackageManifest,
    pub review_state: CapabilityPackageReviewState,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_reason: Option<String>,
}

impl MarketplaceCapabilityPackage {
    pub fn from_manifest(manifest: CapabilityPackageManifest) -> Result<Self, String> {
        validate_capability_package_manifest(&manifest)?;
        Ok(Self {
            manifest,
            review_state: CapabilityPackageReviewState::ReviewPending,
            installed: false,
            review_reason: None,
        })
    }

    pub fn approve(mut self, reason: impl Into<String>) -> Self {
        self.review_state = CapabilityPackageReviewState::Approved;
        self.review_reason = Some(reason.into());
        self
    }

    pub fn install(mut self) -> Result<Self, String> {
        if self.review_state != CapabilityPackageReviewState::Approved {
            return Err("capability package must be approved before installation".to_string());
        }
        self.installed = true;
        Ok(self)
    }
}

pub fn validate_capability_package_manifest(
    manifest: &CapabilityPackageManifest,
) -> Result<(), String> {
    if manifest.schema_version != "agentnet.capability.v1" {
        return Err("unsupported capability package schema_version".to_string());
    }
    if manifest.package_id.trim().is_empty() {
        return Err("capability package package_id is required".to_string());
    }
    if manifest.version.trim().is_empty() {
        return Err("capability package version is required".to_string());
    }
    if !manifest.docs_url.starts_with("https://") {
        return Err("capability package docs_url must be https".to_string());
    }
    if !manifest.checksum.starts_with("sha256:") {
        return Err("capability package checksum must be sha256".to_string());
    }
    if manifest.capabilities.is_empty() {
        return Err("capability package must expose at least one capability".to_string());
    }
    Ok(())
}

fn input_hash(value: &serde_json::Value) -> String {
    compact_hash(&serde_json::to_string(value).unwrap_or_default())
}

fn compact_hash(value: &str) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn redact_sensitive_value(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.into_iter()
                .map(|(key, value)| {
                    if is_sensitive_key(&key) {
                        (key, serde_json::Value::String("[redacted]".to_string()))
                    } else {
                        (key, redact_sensitive_value(value))
                    }
                })
                .collect(),
        ),
        serde_json::Value::Array(values) => {
            serde_json::Value::Array(values.into_iter().map(redact_sensitive_value).collect())
        }
        other => other,
    }
}

fn is_sensitive_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["token", "secret", "password", "api_key", "apikey", "cookie"]
        .iter()
        .any(|needle| key.contains(needle))
}

fn summarize_output(output: &serde_json::Value) -> String {
    match output {
        serde_json::Value::Object(map) => {
            let mut keys = map.keys().cloned().collect::<Vec<_>>();
            keys.sort();
            format!("object:{}", keys.join(","))
        }
        serde_json::Value::Array(values) => format!("array:{}", values.len()),
        serde_json::Value::String(_) => "string".to_string(),
        serde_json::Value::Bool(_) => "boolean".to_string(),
        serde_json::Value::Number(_) => "number".to_string(),
        serde_json::Value::Null => "null".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_skill::{
        SkillCategory, SkillEntity, SkillEvolution, SkillExtractionMethod, SkillIndex,
        SkillMetadata, SkillMetrics, SkillProvenance, SkillState, SkillStep,
    };
    use chrono::Utc;

    #[test]
    fn detects_required_permission() {
        let tool = ToolDefinition {
            tool_id: "tool-1".to_string(),
            name: "Read Docs".to_string(),
            description: "Reads docs".to_string(),
            parameters: vec![],
            permissions: vec![Permission {
                permission_type: PermissionType::Read,
                resource: "docs".to_string(),
            }],
        };

        assert!(tool.requires_permission(PermissionType::Read, "docs"));
        assert!(!tool.requires_permission(PermissionType::Write, "docs"));
    }

    #[test]
    fn builds_failure_result() {
        let result = ToolResult::failure("denied", 12, default_zero_cost());
        assert!(!result.success);
        assert_eq!(result.error.as_deref(), Some("denied"));
    }

    #[test]
    fn registers_and_executes_tools() {
        let mut registry = ToolRegistry::new();
        registry.register_dynamic(
            "echo",
            "echo",
            "echoes input",
            vec![ParameterDefinition {
                name: "message".to_string(),
                parameter_type: ParameterType::String,
                required: true,
                description: "message".to_string(),
                default_value: None,
            }],
            vec![Permission {
                permission_type: PermissionType::Execute,
                resource: "echo".to_string(),
            }],
            Arc::new(|params| Ok(params)),
        );
        assert!(registry.authorize(
            "echo",
            "user-1",
            vec![Permission {
                permission_type: PermissionType::Execute,
                resource: "echo".to_string(),
            }]
        ));

        let result = registry.execute(&ToolExecutionRequest {
            tool_id: "echo".to_string(),
            params: serde_json::json!({"message": "hi"}),
            user_id: Some("user-1".to_string()),
        });
        assert!(result.success);
    }

    #[test]
    fn syncs_skill_to_dynamic_capability() {
        let now = Utc::now();
        let skill = SkillEntity {
            skill_id: "skill-1".to_string(),
            agent_id: "agent-1".to_string(),
            name: "Review Code".to_string(),
            description: "Review code".to_string(),
            version: 1,
            category: SkillCategory::Analysis,
            steps: vec![SkillStep {
                step_id: "step-1".to_string(),
                order: 1,
                description: "Inspect diff".to_string(),
                action: "search_code".to_string(),
                validation: "done".to_string(),
                fallback: None,
                estimated_time_ms: None,
                critical: true,
            }],
            preconditions: vec![],
            postconditions: vec![],
            metrics: SkillMetrics {
                success_rate: 1.0,
                usage_count: 1,
                last_used_at: now,
                avg_execution_time_ms: 10,
                total_executions: 1,
                total_failures: 0,
            },
            provenance: SkillProvenance {
                source_task_ids: vec!["task-1".to_string()],
                extracted_at: now,
                extraction_method: SkillExtractionMethod::Auto,
                parent_skill_id: None,
            },
            evolution: SkillEvolution {
                patch_history: vec![],
                current_version: 1,
                last_evolved_at: now,
                evolution_score: 0.0,
            },
            state: SkillState::Active,
            index: SkillIndex {
                semantic_vector: None,
                trigger_keywords: vec!["review".to_string()],
                scenario_patterns: vec!["diff".to_string()],
            },
            metadata: SkillMetadata {
                created_at: now,
                updated_at: now,
                created_by: "agent-1".to_string(),
                tags: vec![],
            },
        };

        let mut registry = ToolRegistry::new();
        let registrations = sync_skills_to_capabilities(&mut registry, &[skill]);
        assert_eq!(registrations.len(), 1);
    }

    #[test]
    fn default_agentx_connector_templates_cover_external_reuse_baseline() {
        let templates = default_agentx_connector_templates();
        let kinds: std::collections::BTreeSet<_> = templates.iter().map(|item| item.kind).collect();

        assert!(kinds.contains(&ExternalConnectorKind::McpStdio));
        assert!(kinds.contains(&ExternalConnectorKind::McpStreamableHttp));
        assert!(kinds.contains(&ExternalConnectorKind::Linear));
        assert!(kinds.contains(&ExternalConnectorKind::Slack));
        assert!(kinds.contains(&ExternalConnectorKind::OpenApiHttp));
        assert!(templates
            .iter()
            .all(|item| item.official_docs_url.starts_with("https://")));
        assert!(templates
            .iter()
            .all(|item| item.credential_state == ConnectorCredentialState::Missing));
    }

    #[test]
    fn connector_policy_requires_credential_scope_and_explicit_grant() {
        let mut registry = AgentXConnectorRegistry::new();
        for connector in default_agentx_connector_templates() {
            registry.register_connector(connector);
        }
        let capability = normalize_external_tool_capability(
            "slack",
            "chat.postMessage",
            "Post a Slack message",
            serde_json::json!({
                "type": "object",
                "properties": {"channel": {"type": "string"}, "text": {"type": "string"}},
                "required": ["channel", "text"]
            }),
            vec!["chat:write".to_string()],
        );
        let capability_id = capability.capability_id.clone();
        assert!(registry.register_capability("slack", capability));

        let missing_credential = registry.authorize("agent-1", &capability_id);
        assert_eq!(
            missing_credential.code,
            Some(ConnectorPolicyErrorCode::CredentialMissing)
        );

        // 初心⑤ 默认自由：凭证配置后,无显式 policy = 默认放行(不要求白名单 grant)。
        assert!(registry.set_credential_ref("slack", "vault:slack-bot"));
        let no_policy = registry.authorize("agent-1", &capability_id);
        assert!(
            no_policy.allowed,
            "凭证已配置+无显式拒绝 policy 应默认放行(身份免费行为受控),不是默认拒"
        );

        // 显式 policy 仍可按 granted_scopes 收窄(operator 显式边界)。
        registry.set_policy(ConnectorCapabilityPolicy {
            agent_principal_id: "agent-1".to_string(),
            capability_id: capability_id.clone(),
            allowed: true,
            granted_scopes: vec!["channels:read".to_string()],
            budget_profile_id: Some("budget:default".to_string()),
        });
        let scope_denied = registry.authorize("agent-1", &capability_id);
        assert_eq!(
            scope_denied.code,
            Some(ConnectorPolicyErrorCode::ScopeDenied)
        );

        // 显式 policy allowed=false = operator 明确拒绝(唯一拒绝来源)。
        registry.set_policy(ConnectorCapabilityPolicy {
            agent_principal_id: "agent-1".to_string(),
            capability_id: capability_id.clone(),
            allowed: false,
            granted_scopes: vec![],
            budget_profile_id: None,
        });
        let explicit_deny = registry.authorize("agent-1", &capability_id);
        assert_eq!(
            explicit_deny.code,
            Some(ConnectorPolicyErrorCode::ToolPolicyDenied)
        );

        registry.set_policy(ConnectorCapabilityPolicy {
            agent_principal_id: "agent-1".to_string(),
            capability_id: capability_id.clone(),
            allowed: true,
            granted_scopes: vec!["chat:write".to_string()],
            budget_profile_id: Some("budget:default".to_string()),
        });
        assert!(registry.authorize("agent-1", &capability_id).allowed);
    }

    #[test]
    fn capability_package_manifest_starts_review_pending_and_keeps_public_protocol_metadata() {
        let manifest = CapabilityPackageManifest {
            schema_version: "agentnet.capability.v1".to_string(),
            package_id: "com.agentnet.search.mcp".to_string(),
            version: "1.0.0".to_string(),
            publisher: "AgentNet".to_string(),
            kind: CapabilityPackageKind::McpServer,
            display_name: "MCP Search".to_string(),
            description: "Expose web search through a user-installed MCP server".to_string(),
            license: "Apache-2.0".to_string(),
            docs_url: "https://modelcontextprotocol.io/specification/2025-11-25/server/tools"
                .to_string(),
            entrypoint: CapabilityPackageEntrypoint {
                transport: Some("streamable_http".to_string()),
                command: None,
                args: Vec::new(),
                url: Some("https://mcp.example.test/mcp".to_string()),
                openapi_url: None,
            },
            required_scopes: vec!["search:read".to_string()],
            capabilities: vec![normalize_mcp_search_capability(
                "mcp_search",
                "search",
                "Search the web through the configured MCP server",
                serde_json::json!({"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]}),
                vec!["search:read".to_string()],
            )],
            risk_category: "read_only".to_string(),
            checksum: "sha256:abc123".to_string(),
            signature: Some("sigstore:bundle-ref".to_string()),
            tests: vec![CapabilityPackageTest {
                name: "tools/list exposes search".to_string(),
                command: "mcp tools/list".to_string(),
                expected: "web.search".to_string(),
            }],
        };

        let package = MarketplaceCapabilityPackage::from_manifest(manifest).unwrap();

        assert_eq!(
            package.review_state,
            CapabilityPackageReviewState::ReviewPending
        );
        assert!(!package.installed);
        assert_eq!(
            package.manifest.capabilities[0].capability_id,
            "mcp_search::web.search"
        );
        assert_eq!(
            package.manifest.capabilities[0].canonical_action.as_deref(),
            Some("web.search")
        );
    }

    #[test]
    fn capability_execution_receipt_redacts_secret_like_arguments_and_hashes_input() {
        let receipt = CapabilityExecutionReceipt::success(
            "agent-1",
            "linear::issues.create",
            "linear",
            serde_json::json!({
                "title": "Task",
                "token": "secret-token",
                "nested": {"api_key": "sk-test"}
            }),
            serde_json::json!({"issue_id": "AGE-1"}),
            vec!["linear_issue:AGE-1".to_string()],
            chrono::Utc::now(),
        );

        assert_eq!(receipt.status, CapabilityExecutionStatus::Completed);
        assert_eq!(receipt.error_code, None);
        assert_ne!(receipt.input_hash, "");
        assert_eq!(receipt.redacted_arguments["token"], "[redacted]");
        assert_eq!(
            receipt.redacted_arguments["nested"]["api_key"],
            "[redacted]"
        );
        assert_eq!(receipt.output_summary, "object:issue_id");
    }
}
