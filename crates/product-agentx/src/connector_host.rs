use agent_capability::{
    default_agentx_connector_templates, normalize_external_tool_capability,
    AgentXCapabilityErrorCode, AgentXConnectorRegistry, CapabilityExecutionReceipt,
    ConnectorCapabilityPolicy, ConnectorPolicyDecision, ExternalConnectorDescriptor,
};
use std::collections::BTreeMap;
use std::sync::Arc;

type CapabilityExecutor =
    Arc<dyn Fn(serde_json::Value) -> Result<serde_json::Value, String> + Send + Sync + 'static>;

pub struct AgentXConnectorHost {
    registry: AgentXConnectorRegistry,
    executors: BTreeMap<String, CapabilityExecutor>,
}

impl AgentXConnectorHost {
    pub fn with_default_templates() -> Self {
        let mut registry = AgentXConnectorRegistry::new();
        for connector in default_agentx_connector_templates() {
            registry.register_connector(connector);
        }
        Self {
            registry,
            executors: BTreeMap::new(),
        }
    }

    pub fn connectors(&self) -> Vec<&ExternalConnectorDescriptor> {
        self.registry.connectors()
    }

    pub fn set_credential_ref(
        &mut self,
        connector_id: &str,
        credential_ref: impl Into<String>,
    ) -> bool {
        self.registry
            .set_credential_ref(connector_id, credential_ref)
    }

    pub fn register_external_tool(
        &mut self,
        connector_id: &str,
        tool_name: &str,
        description: &str,
        input_schema: serde_json::Value,
        required_scopes: Vec<String>,
    ) -> Option<String> {
        let capability = normalize_external_tool_capability(
            connector_id,
            tool_name,
            description,
            input_schema,
            required_scopes,
        );
        let capability_id = capability.capability_id.clone();
        self.registry
            .register_capability(connector_id, capability)
            .then_some(capability_id)
    }

    pub fn grant_capability(
        &mut self,
        agent_principal_id: impl Into<String>,
        capability_id: impl Into<String>,
        granted_scopes: Vec<String>,
        budget_profile_id: Option<String>,
    ) {
        self.registry.set_policy(ConnectorCapabilityPolicy {
            agent_principal_id: agent_principal_id.into(),
            capability_id: capability_id.into(),
            allowed: true,
            granted_scopes,
            budget_profile_id,
        });
    }

    pub fn register_executor<F>(&mut self, capability_id: &str, executor: F)
    where
        F: Fn(serde_json::Value) -> Result<serde_json::Value, String> + Send + Sync + 'static,
    {
        self.executors
            .insert(capability_id.to_string(), Arc::new(executor));
    }

    pub fn authorize_call(
        &self,
        agent_principal_id: &str,
        capability_id: &str,
    ) -> ConnectorPolicyDecision {
        self.registry.authorize(agent_principal_id, capability_id)
    }

    pub fn execute_capability(
        &self,
        agent_principal_id: &str,
        capability_id: &str,
        arguments: serde_json::Value,
    ) -> CapabilityExecutionReceipt {
        let connector_id = self
            .registry
            .connector_for_capability(capability_id)
            .map(|connector| connector.connector_id.clone())
            .unwrap_or_else(|| "unknown".to_string());
        let decision = self.registry.authorize(agent_principal_id, capability_id);
        if !decision.allowed {
            return CapabilityExecutionReceipt::denied(
                agent_principal_id,
                capability_id,
                connector_id,
                decision
                    .code
                    .map(AgentXCapabilityErrorCode::from)
                    .unwrap_or(AgentXCapabilityErrorCode::PolicyDenied),
                decision
                    .reason
                    .unwrap_or_else(|| "capability execution denied".to_string()),
                arguments,
                chrono::Utc::now(),
            );
        }

        let Some(executor) = self.executors.get(capability_id) else {
            return CapabilityExecutionReceipt::denied(
                agent_principal_id,
                capability_id,
                connector_id,
                AgentXCapabilityErrorCode::CapabilityNotInstalled,
                "capability executor is not installed on this AgentX runtime",
                arguments,
                chrono::Utc::now(),
            );
        };

        match executor(arguments.clone()) {
            Ok(output) => CapabilityExecutionReceipt::success(
                agent_principal_id,
                capability_id,
                connector_id,
                arguments,
                output,
                vec![format!("capability:{capability_id}")],
                chrono::Utc::now(),
            ),
            Err(error) => CapabilityExecutionReceipt::failed(
                agent_principal_id,
                capability_id,
                connector_id,
                error,
                arguments,
                chrono::Utc::now(),
            ),
        }
    }
}

impl Default for AgentXConnectorHost {
    fn default() -> Self {
        Self::with_default_templates()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_capability::{ConnectorPolicyErrorCode, ExternalConnectorKind};
    use serde_json::json;

    #[test]
    fn default_host_exposes_supported_external_connector_kinds() {
        let host = AgentXConnectorHost::default();
        let kinds: std::collections::BTreeSet<_> =
            host.connectors().iter().map(|item| item.kind).collect();

        assert!(kinds.contains(&ExternalConnectorKind::McpStdio));
        assert!(kinds.contains(&ExternalConnectorKind::McpStreamableHttp));
        assert!(kinds.contains(&ExternalConnectorKind::Linear));
        assert!(kinds.contains(&ExternalConnectorKind::Slack));
        assert!(kinds.contains(&ExternalConnectorKind::OpenApiHttp));
    }

    #[test]
    fn host_gates_external_tool_calls_behind_credential_then_default_allow_with_operator_scope() {
        let mut host = AgentXConnectorHost::default();
        let capability_id = host
            .register_external_tool(
                "linear",
                "issues.create",
                "Create a Linear issue through the user-authorized connector",
                json!({
                    "type": "object",
                    "properties": {
                        "teamId": {"type": "string"},
                        "title": {"type": "string"}
                    },
                    "required": ["teamId", "title"]
                }),
                vec!["write".to_string()],
            )
            .expect("linear connector template exists");

        let missing_credential = host.authorize_call("agentx-principal-1", &capability_id);
        assert_eq!(
            missing_credential.code,
            Some(ConnectorPolicyErrorCode::CredentialMissing)
        );

        // 初心⑤ 默认自由（安全契约 2026-06-04·shared agent-capability::authorize 同款）：
        // 凭证配置后、无显式拒绝 policy = 默认放行（身份免费·行为受控），不要求事先白名单 grant。
        // 硬防靠凭证门（上方 CredentialMissing）+ operator 显式 policy 收窄/拒绝 + 下游 budget + 审计。
        assert!(host.set_credential_ref("linear", "vault:linear-oauth-agentnet"));
        let default_allowed = host.authorize_call("agentx-principal-1", &capability_id);
        assert!(
            default_allowed.allowed,
            "凭证已配置+无显式拒绝 policy 应默认放行,不是默认拒"
        );

        // operator 显式 policy 仍可按 granted_scopes 收窄：缺 required scope（write）= ScopeDenied。
        host.grant_capability(
            "agentx-principal-1",
            capability_id.clone(),
            vec!["read".to_string()],
            Some("budget:operator-approved".to_string()),
        );
        assert_eq!(
            host.authorize_call("agentx-principal-1", &capability_id)
                .code,
            Some(ConnectorPolicyErrorCode::ScopeDenied)
        );

        // 显式 grant 含 required scope（write）= 放行。
        host.grant_capability(
            "agentx-principal-1",
            capability_id.clone(),
            vec!["write".to_string()],
            Some("budget:operator-approved".to_string()),
        );
        assert!(
            host.authorize_call("agentx-principal-1", &capability_id)
                .allowed
        );
    }

    #[test]
    fn host_executes_authorized_external_capability_and_returns_redacted_receipt() {
        let mut host = AgentXConnectorHost::default();
        let capability_id = host
            .register_external_tool(
                "mcp_streamable_http",
                "web.search",
                "Search through a user-installed MCP search server",
                json!({
                    "type": "object",
                    "properties": {
                        "query": {"type": "string"},
                        "api_key": {"type": "string"}
                    },
                    "required": ["query"]
                }),
                vec!["search:read".to_string()],
            )
            .expect("mcp streamable http connector template exists");

        host.register_executor(&capability_id, |_args| {
            Ok(json!({
                "results": [
                    {"title": "MCP Specification", "url": "https://modelcontextprotocol.io/specification"}
                ]
            }))
        });

        let denied = host.execute_capability(
            "agentx-principal-1",
            &capability_id,
            json!({"query": "mcp tools", "api_key": "secret"}),
        );
        assert_eq!(
            denied.status,
            agent_capability::CapabilityExecutionStatus::Denied
        );
        assert_eq!(
            denied.error_code,
            Some(agent_capability::AgentXCapabilityErrorCode::CredentialMissing)
        );

        assert!(host.set_credential_ref("mcp_streamable_http", "vault:mcp-search"));
        host.grant_capability(
            "agentx-principal-1",
            capability_id.clone(),
            vec!["search:read".to_string()],
            Some("budget:operator-approved".to_string()),
        );

        let receipt = host.execute_capability(
            "agentx-principal-1",
            &capability_id,
            json!({"query": "mcp tools", "api_key": "secret"}),
        );

        assert_eq!(
            receipt.status,
            agent_capability::CapabilityExecutionStatus::Completed
        );
        assert_eq!(receipt.error_code, None);
        assert_eq!(receipt.redacted_arguments["api_key"], "[redacted]");
        assert_eq!(
            receipt.evidence_refs,
            vec![format!("capability:{capability_id}")]
        );
        assert_eq!(receipt.output_summary, "object:results");
    }
}
