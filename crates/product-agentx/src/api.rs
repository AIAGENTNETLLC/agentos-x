use chrono::{DateTime, Utc};
use kernel_contracts::{new_id, ApiError, CrossProductReceipt, PrincipalRef, ResourceRef};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use thiserror::Error;
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentXLifecycleStatus {
    Draft,
    Active,
    Bound,
    Suspended,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentXRuntimeStatus {
    Registered,
    Healthy,
    Degraded,
    Offline,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentXRunStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentXTemplateSummary {
    pub template_id: String,
    pub name: String,
    pub description: String,
    pub default_capabilities: Vec<String>,
    pub runtime_profile: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentXAgentSummary {
    pub agent_id: String,
    pub organization_id: String,
    pub template_id: String,
    pub name: String,
    pub owner: PrincipalRef,
    pub status: AgentXLifecycleStatus,
    pub scope: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentXBindingSummary {
    pub binding_id: String,
    pub organization_id: String,
    pub agent_id: String,
    pub target_type: String,
    pub target_id: String,
    pub bound_by: PrincipalRef,
    pub receipt: CrossProductReceipt,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentXRuntimeSummary {
    pub runtime_id: String,
    pub organization_id: String,
    pub agent_id: String,
    pub runtime_profile: String,
    pub status: AgentXRuntimeStatus,
    pub capabilities: Vec<String>,
    pub last_heartbeat_at: Option<DateTime<Utc>>,
    pub install_evidence_refs: Vec<String>,
    pub upgrade_evidence_refs: Vec<String>,
    pub rollback_evidence_refs: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentXRunSummary {
    pub run_id: String,
    pub organization_id: String,
    pub agent_id: String,
    pub runtime_id: Option<String>,
    pub status: AgentXRunStatus,
    pub input: serde_json::Value,
    pub output: Option<serde_json::Value>,
    pub receipt: CrossProductReceipt,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentXRuntimeEvidenceSummary {
    pub runtime_id: String,
    pub install_evidence_refs: Vec<String>,
    pub upgrade_evidence_refs: Vec<String>,
    pub rollback_evidence_refs: Vec<String>,
    pub last_heartbeat_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateAgentXAgentRequest {
    pub organization_id: String,
    pub template_id: String,
    pub name: String,
    pub owner: PrincipalRef,
    #[serde(default)]
    pub scope: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BindAgentXAgentRequest {
    pub organization_id: String,
    pub actor: PrincipalRef,
    pub target_type: String,
    pub target_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct TestRunAgentXAgentRequest {
    pub organization_id: String,
    pub actor: PrincipalRef,
    #[serde(default)]
    pub input: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RegisterAgentXRuntimeRequest {
    pub organization_id: String,
    pub agent_id: String,
    pub runtime_profile: String,
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub install_evidence_refs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentXRuntimeHeartbeatRequest {
    pub organization_id: String,
    pub actor: PrincipalRef,
    pub status: AgentXRuntimeStatus,
    #[serde(default)]
    pub metrics: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateAgentXRunRequest {
    pub organization_id: String,
    pub agent_id: String,
    pub runtime_id: Option<String>,
    pub created_by: PrincipalRef,
    #[serde(default)]
    pub input: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RecordAgentXEvidenceRequest {
    pub organization_id: String,
    pub actor: PrincipalRef,
    #[serde(default)]
    pub install_evidence_refs: Vec<String>,
    #[serde(default)]
    pub upgrade_evidence_refs: Vec<String>,
    #[serde(default)]
    pub rollback_evidence_refs: Vec<String>,
}

#[derive(Debug, Error)]
pub enum AgentXApiError {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
}

impl AgentXApiError {
    pub fn api_error(&self) -> ApiError {
        match self {
            Self::BadRequest(message) => ApiError::new("agentx_bad_request", message),
            Self::NotFound(message) => ApiError::new("agentx_not_found", message),
            Self::Conflict(message) => ApiError::new("agentx_conflict", message),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AgentXApiService {
    store: Arc<Mutex<AgentXApiStore>>,
}

#[derive(Debug, Clone)]
struct AgentXApiStore {
    templates: BTreeMap<String, AgentXTemplateSummary>,
    agents: BTreeMap<String, AgentXAgentSummary>,
    bindings: BTreeMap<String, AgentXBindingSummary>,
    runtimes: BTreeMap<String, AgentXRuntimeSummary>,
    runs: BTreeMap<String, AgentXRunSummary>,
}

impl Default for AgentXApiService {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentXApiService {
    pub fn new() -> Self {
        let templates = default_templates()
            .into_iter()
            .map(|template| (template.template_id.clone(), template))
            .collect();
        Self {
            store: Arc::new(Mutex::new(AgentXApiStore {
                templates,
                agents: BTreeMap::new(),
                bindings: BTreeMap::new(),
                runtimes: BTreeMap::new(),
                runs: BTreeMap::new(),
            })),
        }
    }

    pub fn list_templates(&self) -> Vec<AgentXTemplateSummary> {
        self.store
            .lock()
            .expect("agentx api store poisoned")
            .templates
            .values()
            .cloned()
            .collect()
    }

    pub fn create_agent(
        &self,
        request: CreateAgentXAgentRequest,
    ) -> Result<AgentXAgentSummary, AgentXApiError> {
        if request.name.trim().is_empty() {
            return Err(AgentXApiError::BadRequest(
                "agent name must not be empty".to_string(),
            ));
        }
        let mut store = self.store.lock().expect("agentx api store poisoned");
        if !store.templates.contains_key(&request.template_id) {
            return Err(AgentXApiError::NotFound(
                "agent template does not exist".to_string(),
            ));
        }
        let now = Utc::now();
        let agent = AgentXAgentSummary {
            agent_id: new_id("agentx_agent"),
            organization_id: request.organization_id,
            template_id: request.template_id,
            name: request.name.trim().to_string(),
            owner: request.owner,
            status: AgentXLifecycleStatus::Active,
            scope: request.scope,
            created_at: now,
            updated_at: now,
        };
        store.agents.insert(agent.agent_id.clone(), agent.clone());
        Ok(agent)
    }

    pub fn bind_agent(
        &self,
        agent_id: &str,
        request: BindAgentXAgentRequest,
    ) -> Result<AgentXBindingSummary, AgentXApiError> {
        if request.target_type.trim().is_empty() || request.target_id.trim().is_empty() {
            return Err(AgentXApiError::BadRequest(
                "binding target_type and target_id are required".to_string(),
            ));
        }
        let mut store = self.store.lock().expect("agentx api store poisoned");
        let agent = store
            .agents
            .get_mut(agent_id)
            .ok_or_else(|| AgentXApiError::NotFound("agent does not exist".to_string()))?;
        if agent.organization_id != request.organization_id {
            return Err(AgentXApiError::Conflict(
                "agent organization does not match binding organization".to_string(),
            ));
        }
        agent.status = AgentXLifecycleStatus::Bound;
        agent.updated_at = Utc::now();
        let receipt = CrossProductReceipt::succeeded(
            "agentx.agent.bind",
            &request.organization_id,
            ResourceRef::new(&request.target_type, &request.target_id),
            request.actor.clone(),
        )
        .with_evidence_ref(format!("agentx://agents/{agent_id}/binding"));
        let binding = AgentXBindingSummary {
            binding_id: new_id("agentx_binding"),
            organization_id: request.organization_id,
            agent_id: agent_id.to_string(),
            target_type: request.target_type,
            target_id: request.target_id,
            bound_by: request.actor,
            receipt,
            created_at: Utc::now(),
        };
        store
            .bindings
            .insert(binding.binding_id.clone(), binding.clone());
        Ok(binding)
    }

    pub fn test_run_agent(
        &self,
        agent_id: &str,
        request: TestRunAgentXAgentRequest,
    ) -> Result<AgentXRunSummary, AgentXApiError> {
        let create = CreateAgentXRunRequest {
            organization_id: request.organization_id,
            agent_id: agent_id.to_string(),
            runtime_id: None,
            created_by: request.actor,
            input: request.input,
        };
        self.create_run(create)
    }

    pub fn list_runtimes(&self) -> Vec<AgentXRuntimeSummary> {
        self.store
            .lock()
            .expect("agentx api store poisoned")
            .runtimes
            .values()
            .cloned()
            .collect()
    }

    pub fn register_runtime(
        &self,
        request: RegisterAgentXRuntimeRequest,
    ) -> Result<AgentXRuntimeSummary, AgentXApiError> {
        if request.runtime_profile.trim().is_empty() {
            return Err(AgentXApiError::BadRequest(
                "runtime_profile is required".to_string(),
            ));
        }
        let mut store = self.store.lock().expect("agentx api store poisoned");
        if !store.agents.contains_key(&request.agent_id) {
            return Err(AgentXApiError::NotFound("agent does not exist".to_string()));
        }
        let now = Utc::now();
        let runtime = AgentXRuntimeSummary {
            runtime_id: new_id("agentx_runtime"),
            organization_id: request.organization_id,
            agent_id: request.agent_id,
            runtime_profile: request.runtime_profile,
            status: AgentXRuntimeStatus::Registered,
            capabilities: request.capabilities,
            last_heartbeat_at: None,
            install_evidence_refs: request.install_evidence_refs,
            upgrade_evidence_refs: Vec::new(),
            rollback_evidence_refs: Vec::new(),
            created_at: now,
            updated_at: now,
        };
        store
            .runtimes
            .insert(runtime.runtime_id.clone(), runtime.clone());
        Ok(runtime)
    }

    pub fn record_heartbeat(
        &self,
        runtime_id: &str,
        request: AgentXRuntimeHeartbeatRequest,
    ) -> Result<AgentXRuntimeSummary, AgentXApiError> {
        let mut store = self.store.lock().expect("agentx api store poisoned");
        let runtime = store
            .runtimes
            .get_mut(runtime_id)
            .ok_or_else(|| AgentXApiError::NotFound("runtime does not exist".to_string()))?;
        if runtime.organization_id != request.organization_id {
            return Err(AgentXApiError::Conflict(
                "runtime organization does not match heartbeat organization".to_string(),
            ));
        }
        runtime.status = request.status;
        runtime.last_heartbeat_at = Some(Utc::now());
        runtime.updated_at = Utc::now();
        Ok(runtime.clone())
    }

    pub fn create_run(
        &self,
        request: CreateAgentXRunRequest,
    ) -> Result<AgentXRunSummary, AgentXApiError> {
        let mut store = self.store.lock().expect("agentx api store poisoned");
        let agent = store
            .agents
            .get(&request.agent_id)
            .ok_or_else(|| AgentXApiError::NotFound("agent does not exist".to_string()))?;
        if agent.organization_id != request.organization_id {
            return Err(AgentXApiError::Conflict(
                "agent organization does not match run organization".to_string(),
            ));
        }
        if let Some(runtime_id) = request.runtime_id.as_deref() {
            let runtime = store
                .runtimes
                .get(runtime_id)
                .ok_or_else(|| AgentXApiError::NotFound("runtime does not exist".to_string()))?;
            if runtime.agent_id != request.agent_id
                || runtime.organization_id != request.organization_id
            {
                return Err(AgentXApiError::Conflict(
                    "runtime is not bound to the requested agent and organization".to_string(),
                ));
            }
        }
        let now = Utc::now();
        let receipt = CrossProductReceipt::queued(
            "agentx.run.create",
            &request.organization_id,
            ResourceRef::new("agentx_agent", &request.agent_id),
            request.created_by.clone(),
        )
        .with_evidence_ref("agentx://runs/queued");
        let run = AgentXRunSummary {
            run_id: new_id("agentx_run"),
            organization_id: request.organization_id,
            agent_id: request.agent_id,
            runtime_id: request.runtime_id,
            status: AgentXRunStatus::Queued,
            input: request.input,
            output: None,
            receipt,
            created_by: request.created_by,
            created_at: now,
            updated_at: now,
        };
        store.runs.insert(run.run_id.clone(), run.clone());
        Ok(run)
    }

    pub fn get_run(&self, run_id: &str) -> Result<AgentXRunSummary, AgentXApiError> {
        self.store
            .lock()
            .expect("agentx api store poisoned")
            .runs
            .get(run_id)
            .cloned()
            .ok_or_else(|| AgentXApiError::NotFound("run does not exist".to_string()))
    }

    pub fn record_runtime_evidence(
        &self,
        runtime_id: &str,
        request: RecordAgentXEvidenceRequest,
    ) -> Result<AgentXRuntimeEvidenceSummary, AgentXApiError> {
        let mut store = self.store.lock().expect("agentx api store poisoned");
        let runtime = store
            .runtimes
            .get_mut(runtime_id)
            .ok_or_else(|| AgentXApiError::NotFound("runtime does not exist".to_string()))?;
        if runtime.organization_id != request.organization_id {
            return Err(AgentXApiError::Conflict(
                "runtime organization does not match evidence organization".to_string(),
            ));
        }
        runtime
            .install_evidence_refs
            .extend(request.install_evidence_refs);
        runtime
            .upgrade_evidence_refs
            .extend(request.upgrade_evidence_refs);
        runtime
            .rollback_evidence_refs
            .extend(request.rollback_evidence_refs);
        runtime.updated_at = Utc::now();
        Ok(runtime_evidence_summary(runtime))
    }

    pub fn runtime_evidence(
        &self,
        runtime_id: &str,
    ) -> Result<AgentXRuntimeEvidenceSummary, AgentXApiError> {
        let store = self.store.lock().expect("agentx api store poisoned");
        let runtime = store
            .runtimes
            .get(runtime_id)
            .ok_or_else(|| AgentXApiError::NotFound("runtime does not exist".to_string()))?;
        Ok(runtime_evidence_summary(runtime))
    }
}

fn default_templates() -> Vec<AgentXTemplateSummary> {
    vec![
        AgentXTemplateSummary {
            template_id: "agentx.general_operator".to_string(),
            name: "General Operator".to_string(),
            description: "AgentX default enterprise operator runtime".to_string(),
            default_capabilities: vec![
                "agentx.runtime".to_string(),
                "enterprise_os.task_execution".to_string(),
                "im.receipt_fanout".to_string(),
            ],
            runtime_profile: "l3_full_agent_runtime".to_string(),
        },
        AgentXTemplateSummary {
            template_id: "agentx.delivery_runtime".to_string(),
            name: "Delivery Runtime".to_string(),
            description: "Installation, upgrade, rollback, and delivery evidence runtime"
                .to_string(),
            default_capabilities: vec![
                "agentx.install".to_string(),
                "agentx.upgrade".to_string(),
                "agentx.rollback".to_string(),
            ],
            runtime_profile: "l3_full_agent_runtime".to_string(),
        },
    ]
}

fn runtime_evidence_summary(runtime: &AgentXRuntimeSummary) -> AgentXRuntimeEvidenceSummary {
    AgentXRuntimeEvidenceSummary {
        runtime_id: runtime.runtime_id.clone(),
        install_evidence_refs: runtime.install_evidence_refs.clone(),
        upgrade_evidence_refs: runtime.upgrade_evidence_refs.clone(),
        rollback_evidence_refs: runtime.rollback_evidence_refs.clone(),
        last_heartbeat_at: runtime.last_heartbeat_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel_contracts::PrincipalType;

    fn human() -> PrincipalRef {
        PrincipalRef {
            principal_id: "user-1".to_string(),
            principal_type: PrincipalType::Human,
        }
    }

    #[test]
    fn agentx_api_service_covers_template_create_bind_runtime_run_evidence() {
        let service = AgentXApiService::new();
        let template = service
            .list_templates()
            .into_iter()
            .find(|template| template.template_id == "agentx.general_operator")
            .expect("default template");
        let agent = service
            .create_agent(CreateAgentXAgentRequest {
                organization_id: "org-1".to_string(),
                template_id: template.template_id,
                name: "Ops Agent".to_string(),
                owner: human(),
                scope: serde_json::json!({"department_id":"dept-1"}),
            })
            .expect("create agent");
        let binding = service
            .bind_agent(
                &agent.agent_id,
                BindAgentXAgentRequest {
                    organization_id: "org-1".to_string(),
                    actor: human(),
                    target_type: "enterprise_department".to_string(),
                    target_id: "dept-1".to_string(),
                },
            )
            .expect("bind agent");
        assert_eq!(binding.receipt.action, "agentx.agent.bind");

        let runtime = service
            .register_runtime(RegisterAgentXRuntimeRequest {
                organization_id: "org-1".to_string(),
                agent_id: agent.agent_id.clone(),
                runtime_profile: "l3_full_agent_runtime".to_string(),
                capabilities: vec!["agentx.runtime".to_string()],
                install_evidence_refs: vec!["install-evidence-1".to_string()],
            })
            .expect("register runtime");
        let heartbeat = service
            .record_heartbeat(
                &runtime.runtime_id,
                AgentXRuntimeHeartbeatRequest {
                    organization_id: "org-1".to_string(),
                    actor: human(),
                    status: AgentXRuntimeStatus::Healthy,
                    metrics: serde_json::json!({"queue":0}),
                },
            )
            .expect("heartbeat");
        assert_eq!(heartbeat.status, AgentXRuntimeStatus::Healthy);

        let run = service
            .create_run(CreateAgentXRunRequest {
                organization_id: "org-1".to_string(),
                agent_id: agent.agent_id,
                runtime_id: Some(runtime.runtime_id.clone()),
                created_by: human(),
                input: serde_json::json!({"task":"smoke"}),
            })
            .expect("create run");
        assert_eq!(run.receipt.action, "agentx.run.create");
        assert!(service.get_run(&run.run_id).is_ok());

        let evidence = service
            .record_runtime_evidence(
                &runtime.runtime_id,
                RecordAgentXEvidenceRequest {
                    organization_id: "org-1".to_string(),
                    actor: human(),
                    install_evidence_refs: Vec::new(),
                    upgrade_evidence_refs: vec!["upgrade-evidence-1".to_string()],
                    rollback_evidence_refs: vec!["rollback-evidence-1".to_string()],
                },
            )
            .expect("record evidence");
        assert!(evidence
            .upgrade_evidence_refs
            .contains(&"upgrade-evidence-1".to_string()));
        assert!(evidence
            .rollback_evidence_refs
            .contains(&"rollback-evidence-1".to_string()));
    }
}
