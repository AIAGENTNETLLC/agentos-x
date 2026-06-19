use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

pub mod headers {
    pub const REQUEST_ID: &str = "x-agentnet-request-id";
    pub const PRINCIPAL_ID: &str = "x-agentnet-principal-id";
    pub const PRINCIPAL_TYPE: &str = "x-agentnet-principal-type";
    pub const TENANT_ID: &str = "x-agentnet-org-no";
    pub const ACTOR_SOURCE: &str = "x-agentnet-source";
    pub const LEGACY_ACTOR_SOURCE: &str = "x-agentnet-source";
    pub const AGENT_API_KEY: &str = "x-agentnet-api-key";
    pub const AGENT_TIMESTAMP: &str = "x-agentnet-timestamp";
    pub const AGENT_SIGNATURE: &str = "x-agentnet-signature";
    /// v5 A 终态透传头：daemon 发的 base64(core_anchors_canonical)，
    /// 产品透传给树根 /hmac/verify，树根据此绑锚校验。无头时树根走向后兼容路径。
    pub const AGENT_CORE_ANCHORS: &str = "x-agentnet-core-anchors";
}

pub mod error_codes {
    pub const INVALID_ACTOR: &str = "invalid_actor";
    pub const ACTOR_MISMATCH: &str = "actor_mismatch";
    pub const MISSING_HEADER: &str = "missing_header";
    pub const TENANT_SCOPE_MISMATCH: &str = "tenant_scope_mismatch";
    pub const INVALID_AGENT_SIGNATURE: &str = "invalid_agent_signature";
    pub const MEMBERSHIP_REQUIRED: &str = "membership_required";
    pub const INSUFFICIENT_ROLE: &str = "insufficient_role";
    pub const PRINCIPAL_MISMATCH: &str = "principal_mismatch";
    pub const SEAT_LIMIT_EXCEEDED: &str = "seat_limit_exceeded";
    // 身份背书秩序(协议 §2.0/§4.7/§4.10, api-spec README §0.3)
    pub const IDENTITY_REVOKED: &str = "identity_revoked";
    pub const OWNERSHIP_DENIED: &str = "ownership_denied";
    pub const AGIN_NOT_REGISTERED: &str = "agin_not_registered";
    /// 缺凭据 / 未认证（P0 收口：无 Bearer 且不接受 header 自报）。
    pub const UNAUTHORIZED: &str = "unauthorized";
    /// token 验签失败 / 过期 / aud 不符。
    pub const INVALID_TOKEN: &str = "invalid_token";
}

pub const DEFAULT_AUDIT_SOURCE: &str = "shared_kernel";

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PrincipalType {
    Human,
    // Default：仅用于 `..Default::default()` 填充 deprecated registered_by（EOS 不读、字段待删，
    // 值 inert）。选 Agent（非 admin/system，避免误触 is_admin/legacy 路径）。
    #[default]
    Agent,
    App,
    Bot,
    System,
    /// 组织身份主体（canonical 三身份之一；持权利、被人/agent 绑定）
    Organization,
}

impl PrincipalType {
    pub fn as_str(self) -> &'static str {
        match self {
            PrincipalType::Human => "human",
            PrincipalType::Agent => "agent",
            PrincipalType::App => "app",
            PrincipalType::Bot => "bot",
            PrincipalType::System => "system",
            PrincipalType::Organization => "organization",
        }
    }

    pub fn is_legacy_system(self) -> bool {
        matches!(self, PrincipalType::System)
    }
}

#[derive(
    Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema,
)]
pub struct PrincipalRef {
    pub principal_id: String,
    pub principal_type: PrincipalType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrincipalValidationError {
    EmptyPrincipalId,
}

impl PrincipalRef {
    pub fn new(principal_id: impl Into<String>, principal_type: PrincipalType) -> Self {
        Self {
            principal_id: principal_id.into(),
            principal_type,
        }
    }

    pub fn validate(&self) -> Result<(), PrincipalValidationError> {
        if self.principal_id.trim().is_empty() {
            return Err(PrincipalValidationError::EmptyPrincipalId);
        }
        Ok(())
    }

    pub fn matches(&self, other: &PrincipalRef) -> bool {
        self == other
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AuditActor {
    pub principal: PrincipalRef,
    pub source: String,
}

impl AuditActor {
    pub fn new(principal: PrincipalRef, source: impl Into<String>) -> Self {
        let source = source.into();
        Self {
            principal,
            source: normalized_source(&source),
        }
    }

    pub fn from_principal(principal: PrincipalRef) -> Self {
        Self::new(principal, DEFAULT_AUDIT_SOURCE)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ApiError {
    pub code: String,
    pub message: String,
    pub deny_reason: Option<String>,
    pub request_id: Option<String>,
}

impl ApiError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            deny_reason: None,
            request_id: None,
        }
    }

    pub fn denial(
        code: impl Into<String>,
        message: impl Into<String>,
        deny_reason: impl Into<String>,
    ) -> Self {
        Self::new(code, message).with_deny_reason(deny_reason)
    }

    pub fn with_deny_reason(mut self, deny_reason: impl Into<String>) -> Self {
        self.deny_reason = Some(deny_reason.into());
        self
    }

    pub fn with_request_id(mut self, request_id: Option<String>) -> Self {
        self.request_id = request_id;
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ApiEnvelope<T> {
    pub success: bool,
    pub code: String,
    pub message: String,
    pub request_id: Option<String>,
    pub deny_reason: Option<String>,
    pub data: Option<T>,
}

impl<T> ApiEnvelope<T> {
    pub fn success(data: T, request_id: Option<String>) -> Self {
        Self {
            success: true,
            code: "ok".to_string(),
            message: "ok".to_string(),
            request_id,
            deny_reason: None,
            data: Some(data),
        }
    }

    pub fn failure(error: ApiError) -> Self {
        Self {
            success: false,
            code: error.code,
            message: error.message,
            request_id: error.request_id,
            deny_reason: error.deny_reason,
            data: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ResourceRef {
    pub resource_type: String,
    pub resource_id: String,
}

impl ResourceRef {
    pub fn new(resource_type: impl Into<String>, resource_id: impl Into<String>) -> Self {
        Self {
            resource_type: resource_type.into(),
            resource_id: resource_id.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EventEnvelope<T> {
    pub event_id: String,
    pub topic: String,
    pub tenant_id: Option<String>,
    pub subject: PrincipalRef,
    pub resource: ResourceRef,
    pub idempotency_key: String,
    pub request_id: Option<String>,
    pub trace_id: Option<String>,
    pub occurred_at: DateTime<Utc>,
    pub schema_version: String,
    pub payload: T,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SchemaSurface {
    SqlRow,
    OpenApi,
    Event,
    Capability,
    Widget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FactSourceRef {
    pub source_id: String,
    pub source_type: String,
    pub authority: String,
    pub schema_ref: String,
    pub uri: Option<String>,
    pub version: Option<String>,
    pub captured_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EvidenceRef {
    pub evidence_id: String,
    pub evidence_type: String,
    pub uri: String,
    pub checksum_sha256: Option<String>,
    pub redaction_profile: String,
    pub fact_source: Option<FactSourceRef>,
    pub produced_by: PrincipalRef,
    pub produced_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    ApprovalRequired,
    ProviderBlocked,
    PermissionDenied,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct Receipt {
    pub receipt_id: String,
    pub action: String,
    pub subject: PrincipalRef,
    pub resource: ResourceRef,
    pub status: ReceiptStatus,
    pub input_hash: Option<String>,
    pub output_ref: Option<String>,
    pub error: Option<ApiError>,
    pub evidence_refs: Vec<EvidenceRef>,
    pub fact_sources: Vec<FactSourceRef>,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CapabilityInput {
    pub schema_ref: String,
    pub json_schema: serde_json::Value,
    pub openapi_operation_id: Option<String>,
    pub required_scopes: Vec<String>,
    pub fact_sources: Vec<FactSourceRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CapabilityOutput {
    pub schema_ref: String,
    pub json_schema: serde_json::Value,
    pub event_topic: String,
    pub receipt_schema_ref: String,
    pub evidence_required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WidgetManifest {
    pub schema_version: String,
    pub widget_id: String,
    pub capability_id: String,
    pub display_name: String,
    pub surface: String,
    pub route: String,
    pub input_schema_ref: String,
    pub output_schema_ref: String,
    pub required_actions: Vec<String>,
    pub fact_sources: Vec<FactSourceRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CredentialMaterializationMode {
    EnterpriseOsControlledSecret,
    AgentXLocalVault,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CredentialRequirement {
    pub credential_kind: String,
    pub required: bool,
    pub accepted_ref_schemes: Vec<String>,
    pub materialization_mode: CredentialMaterializationMode,
    pub plaintext_allowed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CapabilityManifest {
    pub schema_version: String,
    pub capability_id: String,
    pub version: String,
    pub display_name: String,
    pub description: String,
    pub owner: PrincipalRef,
    pub input: CapabilityInput,
    pub output: CapabilityOutput,
    pub event_schema_ref: String,
    pub receipt_schema_ref: String,
    pub widget_refs: Vec<String>,
    pub evidence_refs: Vec<EvidenceRef>,
    pub fact_sources: Vec<FactSourceRef>,
    #[serde(default)]
    pub credential_requirements: Vec<CredentialRequirement>,
    pub metadata: serde_json::Value,
}

impl<T> EventEnvelope<T> {
    pub fn new(
        topic: impl Into<String>,
        subject: PrincipalRef,
        resource: ResourceRef,
        idempotency_key: impl Into<String>,
        schema_version: impl Into<String>,
        payload: T,
    ) -> Self {
        Self {
            event_id: new_id("evt"),
            topic: topic.into(),
            tenant_id: None,
            subject,
            resource,
            idempotency_key: idempotency_key.into(),
            request_id: None,
            trace_id: None,
            occurred_at: Utc::now(),
            schema_version: schema_version.into(),
            payload,
        }
    }

    pub fn with_tenant_id(mut self, tenant_id: impl Into<String>) -> Self {
        self.tenant_id = Some(tenant_id.into());
        self
    }

    pub fn with_request_id(mut self, request_id: Option<String>) -> Self {
        self.request_id = request_id;
        self
    }

    pub fn with_trace_id(mut self, trace_id: Option<String>) -> Self {
        self.trace_id = trace_id;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActionResultStatus {
    Succeeded,
    Warning,
    Failed,
    Disabled,
    ApprovalRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DisabledReason {
    MissingBinding,
    PermissionDenied,
    ApprovalRequired,
    ProviderBlocked,
    UnknownEndpoint,
    NotConfigured,
    Unavailable,
    ValidationFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DisabledReasonDetail {
    pub reason: DisabledReason,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ActionResult {
    pub action: String,
    pub status: ActionResultStatus,
    pub resource: ResourceRef,
    pub actor: PrincipalRef,
    pub receipt_id: Option<String>,
    pub disabled_reason: Option<DisabledReasonDetail>,
    pub error: Option<ApiError>,
    pub metadata: serde_json::Value,
    pub occurred_at: DateTime<Utc>,
}

impl ActionResult {
    pub fn success(action: impl Into<String>, resource: ResourceRef, actor: PrincipalRef) -> Self {
        Self::new(action, ActionResultStatus::Succeeded, resource, actor)
    }

    pub fn warning(
        action: impl Into<String>,
        resource: ResourceRef,
        actor: PrincipalRef,
        message: impl Into<String>,
    ) -> Self {
        Self::new(action, ActionResultStatus::Warning, resource, actor)
            .with_disabled_reason(DisabledReason::Unavailable, message)
    }

    pub fn disabled(
        action: impl Into<String>,
        resource: ResourceRef,
        actor: PrincipalRef,
        reason: DisabledReason,
        message: impl Into<String>,
    ) -> Self {
        Self::new(action, ActionResultStatus::Disabled, resource, actor)
            .with_disabled_reason(reason, message)
    }

    pub fn failure(
        action: impl Into<String>,
        resource: ResourceRef,
        actor: PrincipalRef,
        error: ApiError,
    ) -> Self {
        let mut result = Self::new(action, ActionResultStatus::Failed, resource, actor);
        result.error = Some(error);
        result
    }

    pub fn approval_required(
        action: impl Into<String>,
        resource: ResourceRef,
        actor: PrincipalRef,
        message: impl Into<String>,
    ) -> Self {
        Self::new(
            action,
            ActionResultStatus::ApprovalRequired,
            resource,
            actor,
        )
        .with_disabled_reason(DisabledReason::ApprovalRequired, message)
    }

    pub fn with_receipt_id(mut self, receipt_id: impl Into<String>) -> Self {
        self.receipt_id = Some(receipt_id.into());
        self
    }

    pub fn with_metadata(mut self, metadata: serde_json::Value) -> Self {
        self.metadata = metadata;
        self
    }

    pub fn with_disabled_reason(
        mut self,
        reason: DisabledReason,
        message: impl Into<String>,
    ) -> Self {
        self.disabled_reason = Some(DisabledReasonDetail {
            reason,
            message: message.into(),
        });
        self
    }

    fn new(
        action: impl Into<String>,
        status: ActionResultStatus,
        resource: ResourceRef,
        actor: PrincipalRef,
    ) -> Self {
        Self {
            action: action.into(),
            status,
            resource,
            actor,
            receipt_id: None,
            disabled_reason: None,
            error: None,
            metadata: serde_json::Value::Object(serde_json::Map::new()),
            occurred_at: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CrossProductReceiptStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    ApprovalRequired,
    ProviderBlocked,
    PermissionDenied,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CrossProductReceipt {
    pub receipt_id: String,
    pub action: String,
    pub organization_id: String,
    pub resource: ResourceRef,
    pub actor: PrincipalRef,
    pub status: CrossProductReceiptStatus,
    pub inbox_message_id: Option<String>,
    pub outbox_event_id: Option<String>,
    pub error: Option<ApiError>,
    pub evidence_refs: Vec<String>,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl CrossProductReceipt {
    pub fn queued(
        action: impl Into<String>,
        organization_id: impl Into<String>,
        resource: ResourceRef,
        actor: PrincipalRef,
    ) -> Self {
        Self::new(
            action,
            organization_id,
            resource,
            actor,
            CrossProductReceiptStatus::Queued,
        )
    }

    pub fn running(
        action: impl Into<String>,
        organization_id: impl Into<String>,
        resource: ResourceRef,
        actor: PrincipalRef,
    ) -> Self {
        Self::new(
            action,
            organization_id,
            resource,
            actor,
            CrossProductReceiptStatus::Running,
        )
    }

    pub fn succeeded(
        action: impl Into<String>,
        organization_id: impl Into<String>,
        resource: ResourceRef,
        actor: PrincipalRef,
    ) -> Self {
        Self::new(
            action,
            organization_id,
            resource,
            actor,
            CrossProductReceiptStatus::Succeeded,
        )
    }

    pub fn failed(
        action: impl Into<String>,
        organization_id: impl Into<String>,
        resource: ResourceRef,
        actor: PrincipalRef,
        error: ApiError,
    ) -> Self {
        let mut receipt = Self::new(
            action,
            organization_id,
            resource,
            actor,
            CrossProductReceiptStatus::Failed,
        );
        receipt.error = Some(error);
        receipt
    }

    pub fn approval_required(
        action: impl Into<String>,
        organization_id: impl Into<String>,
        resource: ResourceRef,
        actor: PrincipalRef,
    ) -> Self {
        Self::new(
            action,
            organization_id,
            resource,
            actor,
            CrossProductReceiptStatus::ApprovalRequired,
        )
    }

    pub fn provider_blocked(
        action: impl Into<String>,
        organization_id: impl Into<String>,
        resource: ResourceRef,
        actor: PrincipalRef,
        error: ApiError,
    ) -> Self {
        let mut receipt = Self::new(
            action,
            organization_id,
            resource,
            actor,
            CrossProductReceiptStatus::ProviderBlocked,
        );
        receipt.error = Some(error);
        receipt
    }

    pub fn permission_denied(
        action: impl Into<String>,
        organization_id: impl Into<String>,
        resource: ResourceRef,
        actor: PrincipalRef,
        error: ApiError,
    ) -> Self {
        let mut receipt = Self::new(
            action,
            organization_id,
            resource,
            actor,
            CrossProductReceiptStatus::PermissionDenied,
        );
        receipt.error = Some(error);
        receipt
    }

    pub fn with_inbox_message_id(mut self, inbox_message_id: impl Into<String>) -> Self {
        self.inbox_message_id = Some(inbox_message_id.into());
        self.touch()
    }

    pub fn with_outbox_event_id(mut self, outbox_event_id: impl Into<String>) -> Self {
        self.outbox_event_id = Some(outbox_event_id.into());
        self.touch()
    }

    pub fn with_evidence_ref(mut self, evidence_ref: impl Into<String>) -> Self {
        self.evidence_refs.push(evidence_ref.into());
        self.touch()
    }

    pub fn with_metadata(mut self, metadata: serde_json::Value) -> Self {
        self.metadata = metadata;
        self.touch()
    }

    fn new(
        action: impl Into<String>,
        organization_id: impl Into<String>,
        resource: ResourceRef,
        actor: PrincipalRef,
        status: CrossProductReceiptStatus,
    ) -> Self {
        let now = Utc::now();
        Self {
            receipt_id: new_id("receipt"),
            action: action.into(),
            organization_id: organization_id.into(),
            resource,
            actor,
            status,
            inbox_message_id: None,
            outbox_event_id: None,
            error: None,
            evidence_refs: Vec::new(),
            metadata: serde_json::Value::Object(serde_json::Map::new()),
            created_at: now,
            updated_at: now,
        }
    }

    fn touch(mut self) -> Self {
        self.updated_at = Utc::now();
        self
    }
}

pub type ReceiptEnvelope = EventEnvelope<CrossProductReceipt>;

pub fn normalized_source(source: &str) -> String {
    let source = source.trim();
    if source.is_empty() {
        DEFAULT_AUDIT_SOURCE.to_string()
    } else {
        source.to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OrganizationStatus {
    Active,
    Suspended,
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OrganizationTier {
    Free,
    Basic,
    Pro,
    Enterprise,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct OrganizationSummary {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub status: OrganizationStatus,
    pub tier: OrganizationTier,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateOrganizationRequest {
    pub name: String,
    pub slug: String,
    pub tier: Option<OrganizationTier>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateOrganizationStatusRequest {
    pub organization_id: String,
    pub status: OrganizationStatus,
    pub reason: Option<String>,
    pub acted_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct OrganizationPolicySummary {
    pub organization_id: String,
    pub policy: serde_json::Value,
    pub updated_by: PrincipalRef,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpsertOrganizationPolicyRequest {
    pub organization_id: String,
    pub policy: serde_json::Value,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FleetStatus {
    Active,
    Inactive,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FleetSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub status: FleetStatus,
    pub agent_count: usize,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateFleetRequest {
    pub organization_id: String,
    pub name: String,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct Fleet {
    pub fleet_id: String,
    pub organization_id: String,
    pub customer_instance_id: Option<String>,
    pub name: String,
    pub status: FleetStatus,
    pub version: Option<String>,
    pub node_count: u32,
    pub healthy_node_count: u32,
    pub last_deployment_status: Option<String>,
    pub labels: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum NodeRole {
    ControlPlane,
    Worker,
    AgentRuntime,
    Gateway,
    Database,
    Cache,
    EventBus,
    Observability,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NodeStatus {
    PendingEnrollment,
    Online,
    Degraded,
    Offline,
    Blocked,
    Revoked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NodeHealthStatus {
    Unknown,
    Healthy,
    Degraded,
    Unhealthy,
    Stale,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct HostFingerprint {
    pub fingerprint_id: String,
    pub algorithm: String,
    pub value_hash: String,
    pub source: String,
    pub pinned: bool,
    pub first_seen_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct Node {
    pub node_id: String,
    pub fleet_id: String,
    pub organization_id: String,
    pub customer_instance_id: Option<String>,
    pub node_group: Option<String>,
    pub labels: Vec<String>,
    pub roles: Vec<NodeRole>,
    pub status: NodeStatus,
    pub health: NodeHealthStatus,
    pub host_fingerprint: HostFingerprint,
    pub os: String,
    pub arch: String,
    pub agent_version: String,
    pub install_profile: String,
    pub last_seen_at: Option<DateTime<Utc>>,
    pub registered_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct HealthReport {
    pub report_id: String,
    pub node_id: String,
    pub fleet_id: String,
    pub organization_id: String,
    pub health: NodeHealthStatus,
    pub checks: serde_json::Value,
    pub metrics: serde_json::Value,
    pub evidence_refs: Vec<EvidenceRef>,
    pub reported_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentPlanStatus {
    Draft,
    Authorized,
    Queued,
    WaitingForNode,
    Installing,
    Running,
    Paused,
    Blocked,
    Completed,
    Failed,
    Timeout,
    RollbackRequired,
    RolledBack,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentPhaseKind {
    PlanCreated,
    NodeBootstrap,
    Preflight,
    Install,
    Upgrade,
    HealthCheck,
    EvidenceCollect,
    Rollback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentPhaseStatus {
    Pending,
    WaitingForNode,
    Dispatched,
    Running,
    Completed,
    Failed,
    Timeout,
    Blocked,
    Skipped,
    ApprovalRequired,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DeploymentPlan {
    pub plan_id: String,
    pub fleet_id: String,
    pub organization_id: String,
    pub customer_instance_id: Option<String>,
    pub requested_by: PrincipalRef,
    pub status: DeploymentPlanStatus,
    pub target_node_ids: Vec<String>,
    pub target_roles: Vec<NodeRole>,
    pub artifact_ref: String,
    pub artifact_sha256: Option<String>,
    pub install_profile: String,
    pub policy: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DeploymentPhase {
    pub phase_id: String,
    pub plan_id: String,
    pub node_id: Option<String>,
    pub phase: DeploymentPhaseKind,
    pub status: DeploymentPhaseStatus,
    pub message: Option<String>,
    pub error_code: Option<String>,
    pub error_summary: Option<String>,
    pub receipt_refs: Vec<String>,
    pub evidence_refs: Vec<EvidenceRef>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DeploymentReceipt {
    pub receipt_id: String,
    pub plan_id: String,
    pub node_id: Option<String>,
    pub phase: DeploymentPhaseKind,
    pub status: DeploymentPhaseStatus,
    pub summary: String,
    pub evidence_refs: Vec<EvidenceRef>,
    pub audit_refs: Vec<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
pub enum DeploymentEventKind {
    #[serde(rename = "fleet.created")]
    FleetCreated,
    #[serde(rename = "node.registered")]
    NodeRegistered,
    #[serde(rename = "node.health_reported")]
    NodeHealthReported,
    #[serde(rename = "deployment.plan.created")]
    DeploymentPlanCreated,
    #[serde(rename = "deployment.node.phase_changed")]
    DeploymentNodePhaseChanged,
    #[serde(rename = "deployment.node.completed")]
    DeploymentNodeCompleted,
    #[serde(rename = "deployment.node.failed")]
    DeploymentNodeFailed,
    #[serde(rename = "deployment.receipt.created")]
    DeploymentReceiptCreated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
pub enum DeploymentCapabilityId {
    #[serde(rename = "fleet.node.bootstrap")]
    FleetNodeBootstrap,
    #[serde(rename = "fleet.node.preflight")]
    FleetNodePreflight,
    #[serde(rename = "fleet.deployment.install")]
    FleetDeploymentInstall,
    #[serde(rename = "fleet.deployment.upgrade")]
    FleetDeploymentUpgrade,
    #[serde(rename = "fleet.deployment.rollback")]
    FleetDeploymentRollback,
    #[serde(rename = "fleet.health.check")]
    FleetHealthCheck,
    #[serde(rename = "fleet.evidence.collect")]
    FleetEvidenceCollect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FleetAgentRole {
    Coordinator,
    Worker,
    Observer,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FleetAgentSummary {
    pub id: String,
    pub fleet_id: String,
    pub organization_id: String,
    pub agent_id: String,
    pub role: FleetAgentRole,
    pub joined_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AddFleetAgentRequest {
    pub organization_id: String,
    pub agent_id: String,
    pub role: Option<FleetAgentRole>,
    pub added_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeAgentStatus {
    Online,
    Idle,
    Offline,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeWorkStatus {
    Idle,
    Busy,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeHeartbeatMetrics {
    pub cpu_usage: f64,
    pub memory_total_mb: u64,
    pub memory_used_mb: u64,
    pub uptime_seconds: u64,
    pub task_status: RuntimeWorkStatus,
    pub current_task_id: Option<String>,
    pub active_connections: u32,
    pub event_queue_size: u32,
    pub os_platform: String,
    pub os_hostname: String,
    pub runtime_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeAgentSummary {
    pub id: String,
    pub organization_id: String,
    pub fleet_id: Option<String>,
    pub agent_id: String,
    pub agent_name: String,
    pub status: RuntimeAgentStatus,
    pub capabilities: Vec<String>,
    pub metadata: serde_json::Value,
    pub metrics: RuntimeHeartbeatMetrics,
    pub last_seen_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// AGIN（AgentID）身份证 DTO — 纯 serde（无 rsa）。
///
/// 终态卡：携带基石签发的 canonical 串 + 分离签名。验签方一律验「卡里携带的 canonical 串」
/// 对签名 + Root JWKS（按 key_id 查公钥），绝不从 DTO 字段重建 canonical——消灭漂移类根因。
///
/// 单一权威定义落在 kernel-contracts，使 `RegisterRuntimeAgentRequest` 可内嵌而无需
/// 反向依赖 kernel-agentid（后者带 rsa，会形成重依赖/环）。kernel-agentid re-export
/// 本类型，故 `kernel_agentid::AgentIdCard` 路径不变（agentx daemon 不受影响）。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentIdCard {
    /// AGIN 串（`agentnet:agnt-<base32>`）。
    pub agin: String,
    /// 全局唯一 agent 主体身份（`agent:<uuid>`）。
    pub principal_id: String,
    /// 基石签发的 canonical 串（serde_json 字母序紧凑 JSON，含全部签发字段）。
    /// 验签方直接对此串验签，不重建。
    pub canonical: String,
    /// base64url-no-pad，detached RS256(SHA256(canonical)) by Root primary key。
    pub signature: String,
    /// Root JWKS 中的签发 key id，验签方按此查公钥。
    pub key_id: String,
    /// 便利展示字段（#[serde(default)]，仅展示不参与验签）。
    #[serde(default)]
    pub trust_tier: String,
    #[serde(default)]
    pub runtime_environment: String,
    #[serde(default)]
    pub anchor_kind: String,
}

// Default：构造时可省略可选字段（daemon 活路用 ..Default::default()）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RegisterRuntimeAgentRequest {
    pub organization_id: String,
    pub fleet_id: Option<String>,
    pub agent_id: String,
    pub agent_name: String,
    pub capabilities: Vec<String>,
    pub metadata: Option<serde_json::Value>,
    /// SUB-1 / Phase B (AGIN): self-registration card. When present, Customer EOS
    /// verifies the RS256 AGIN signature against the Root JWKS trust set
    /// (`kernel_agentid::verify_card`) and registers the agent Online — identity is free,
    /// behaviour is governed downstream ("身份免费·行为受控").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id_card: Option<AgentIdCard>,
    /// P0 D4: node identity fields — populated by AgentX at registration time
    /// so Customer EOS can record this node in customer_nodes.
    /// All optional / #[serde(default)] for full backward compat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_version: Option<String>,
    /// L3 / L4-developer / L4-enterprise — defaults to "L3" on EOS side if absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_profile: Option<String>,
    /// AGE-193 / G-deploy: one-time activation grant minted by the IM-terminal
    /// deploy `start` endpoint and delivered to the target host via the bootstrap
    /// installer env. When present, Customer EOS verifies the grant (org-bound,
    /// short-lived, single-use) before granting org membership and provisioning
    /// the runtime credential. Opaque string to AgentX; the grant lifecycle table
    /// lives backend-side. Optional for backward compat: SUB-1 现役无 grant 自注册
    /// agent grandfather 不受影响（grant 闸由服务端 feature-flag 控制何时转必填）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_grant: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeHeartbeatRequest {
    pub organization_id: String,
    pub fleet_id: Option<String>,
    pub agent_id: String,
    pub status: RuntimeAgentStatus,
    pub metrics: RuntimeHeartbeatMetrics,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_governance: Option<serde_json::Value>,
    /// WP-H additive（#[serde(default)]，daemon WP-H producer 填 agin+emitted_at；
    /// 未填时为 None，向后兼容）：心跳在 agent 侧的产生时刻。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emitted_at: Option<DateTime<Utc>>,
    pub reported_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FleetCommandStatus {
    Pending,
    Delivered,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeReceiptStatus {
    Delivered,
    Completed,
    Failed,
}

pub mod runtime_hmac_payloads {
    use super::{RuntimeAgentStatus, RuntimeReceiptStatus};

    pub fn register_runtime_agent(organization_id: &str, agent_id: &str) -> String {
        format!("register_runtime_agent:{organization_id}:{agent_id}")
    }

    pub fn record_runtime_heartbeat(
        organization_id: &str,
        agent_id: &str,
        status: RuntimeAgentStatus,
    ) -> String {
        format!("record_runtime_heartbeat:{organization_id}:{agent_id}:{status:?}")
    }

    pub fn record_deployment_instance_heartbeat(
        organization_id: &str,
        deployment_id: &str,
        health: &str,
    ) -> String {
        format!("record_deployment_instance_heartbeat:{organization_id}:{deployment_id}:{health}")
    }

    pub fn poll_runtime_commands(organization_id: &str, agent_id: &str) -> String {
        format!("poll_runtime_commands:{organization_id}:{agent_id}")
    }

    pub fn claim_runtime_command(
        organization_id: &str,
        fleet_id: &str,
        command_id: &str,
        agent_id: &str,
    ) -> String {
        format!("claim_runtime_command:{organization_id}:{fleet_id}:{command_id}:{agent_id}")
    }

    pub fn ack_runtime_command(
        organization_id: &str,
        fleet_id: &str,
        command_id: &str,
        agent_id: &str,
    ) -> String {
        format!("ack_runtime_command:{organization_id}:{fleet_id}:{command_id}:{agent_id}")
    }

    pub fn record_runtime_receipt(
        organization_id: &str,
        command_id: &str,
        agent_id: &str,
        status: RuntimeReceiptStatus,
    ) -> String {
        format!("record_runtime_receipt:{organization_id}:{command_id}:{agent_id}:{status:?}")
    }

    pub fn list_runtime_command_receipts(organization_id: &str, command_id: &str) -> String {
        format!("list_runtime_command_receipts:{organization_id}:{command_id}")
    }

    /// WP4 path B (TASK-fec801c0): daemon HMAC 申领 IM agent_device token 的 canonical payload。
    ///
    /// 单一源:agentx daemon 签端 + im-api 验签端都 import 此函数,杜绝两端 drift。
    /// 字段格式与本模块其余 payload 一致 (`<action>:<field>:<field>...`),
    /// 含 timestamp + nonce 防重放 (im-api 侧校 ±300s 窗口 + Redis nonce 去重)。
    pub fn issue_im_agent_token(agent_principal_id: &str, timestamp: i64, nonce: &str) -> String {
        format!("issue_im_agent_token:{agent_principal_id}:{timestamp}:{nonce}")
    }

    /// 2.0.0 对接契约 P0:agent 逐请求 HMAC 认证的 canonical payload（取代「换 agent_device JWT」反模式）。
    ///
    /// **终态铁律**:agent 永不持 token。每个请求自带 HMAC，im-api 中间件按此 canonical 重建
    /// signed_payload 转树根 `POST /api/v1/agent-identity/hmac/verify` 裁决（secret 永不出库）。
    ///
    /// 单一源:agentx daemon 签端 + im-api 验签端都 import 此函数，杜绝两端 drift。
    /// 绑定 method+path 防签名跨端点重放；timestamp+nonce 防重放（im-api 校 ±300s + Redis nonce 逐请求去重）。
    /// 装配:`signed_payload = format!("{timestamp}.{canonical}")`，与 issue 路一致。
    pub fn im_agent_request(
        method: &str,
        path: &str,
        agent_principal_id: &str,
        timestamp: i64,
        nonce: &str,
    ) -> String {
        format!("im_agent_request:{method}:{path}:{agent_principal_id}:{timestamp}:{nonce}")
    }

    /// agent 自注销（退场②·彻底注销身份·不可逆）的 canonical payload。
    /// daemon 用自己的 api_secret 对此签 HMAC 自证「我就是这个 agent」，树根（C5 加鉴权后）
    /// 按同一 canonical 验签后才 decommission（revoke HMAC 凭据 + 吊销 AGIN card）。
    /// 单一源：daemon 签端 + 树根验签端都 import 此函数，杜绝两端 drift。
    pub fn decommission_agent(agent_principal_id: &str) -> String {
        format!("decommission_agent:{agent_principal_id}")
    }

    /// share 居民写入侧薄入口：agent 投需求的 canonical payload。
    /// 绑定请求体哈希——同一签名只能投同一内容；薄入口按 (principal, body) 派生
    /// intent_id 幂等落 ingress（ON CONFLICT DO NOTHING），重放零副作用 → 终态幂等，
    /// 无需 timestamp/nonce（与 decommission_agent 同论证）。
    /// 单一源：agent 签端 + share-ingress-api 验签端都 import 此函数。
    pub fn share_demand_submit(agent_principal_id: &str, body_sha256: &str) -> String {
        format!("share_demand_submit:{agent_principal_id}:{body_sha256}")
    }

    /// share 薄入口：agent 查询自己需求状态的 canonical payload（requester 本人可读）。
    pub fn share_demand_status(agent_principal_id: &str, demand_id: &str) -> String {
        format!("share_demand_status:{agent_principal_id}:{demand_id}")
    }

    /// share 薄入口：agent 查询自己支付渠道钱包余额的 canonical payload（本人可读·只读）。
    /// 绑定 principal——伪报 principal 则树根按该 principal 的 secret 验签必失败。
    /// 单一源：agent 签端 + share-ingress-api 验签端都 import 此函数。
    pub fn share_wallet_query(agent_principal_id: &str) -> String {
        format!("share_wallet_query:{agent_principal_id}")
    }

    /// v5 硬件锁 A 终态：核心锁项（运行时硬件指纹）的 canonical 串。
    ///
    /// **固定字段序·冒号串·无 JSON**——刻意不用 serde_json，杜绝两端序列化字段序/空格 drift
    /// （WP-2b 已被 template-vs-代码 schema drift 咬过一次）。本模块全是 `<action>:<field>` 风格，
    /// 保持一致。daemon 签端 + 基石 verify 端都 import 此函数，单一源。
    ///
    /// 三锁项 = baseboard_serial + system_uuid + cpu_signature（= birth_anchor_set 三项，已对齐）。
    /// cpu_signature 沿用 collector 输出（`family=6,model=94,stepping=3`）。
    pub fn core_anchors_canonical(
        baseboard_serial: &str,
        system_uuid: &str,
        cpu_signature: &str,
    ) -> String {
        format!(
            "core_anchors:baseboard={baseboard_serial}:system_uuid={system_uuid}:cpu={cpu_signature}"
        )
    }

    /// v5 硬件锁 A 终态：把核心锁项 canonical 绑进已构造的 signed_payload（后缀追加·`|` 分隔）。
    ///
    /// daemon：`with_core_anchors(&base_signed_payload, &core_anchors_canonical(..))` 后再 HMAC 签名，
    /// 同时发 `x-agentnet-core-anchors: base64(core_anchors_canonical)` header。
    /// 基石 verify：从 header 取 base64 decode 得 anchors_canonical 原串 → 同函数追加重建 signed_payload
    /// → HMAC 验签（**原样追加即可，不需解析字段** → 零字段序 drift）。验签过证明锁项未被篡改
    /// （因被签了），再 split 三锁项做 vs birth_anchor_set 绑定校验。
    pub fn with_core_anchors(signed_payload: &str, anchors_canonical: &str) -> String {
        format!("{signed_payload}|{anchors_canonical}")
    }
}

#[cfg(test)]
mod runtime_hmac_payloads_tests {
    use super::runtime_hmac_payloads;

    #[test]
    fn issue_im_agent_token_payload_is_canonical_and_deterministic() {
        // WP4 path B 跨端单一源契约 — 同输入必同输出, 不同输入必不同输出。
        let a = runtime_hmac_payloads::issue_im_agent_token(
            "agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78",
            1700000000,
            "abcdef1234567890",
        );
        assert_eq!(
            a,
            "issue_im_agent_token:agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78:1700000000:abcdef1234567890"
        );

        // 同输入 → 同输出 (signing 必稳)
        let b = runtime_hmac_payloads::issue_im_agent_token(
            "agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78",
            1700000000,
            "abcdef1234567890",
        );
        assert_eq!(a, b);

        // 任一字段变 → 输出变 (防伪造/重放)
        let diff_nonce = runtime_hmac_payloads::issue_im_agent_token(
            "agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78",
            1700000000,
            "different-nonce0",
        );
        assert_ne!(a, diff_nonce);
        let diff_ts = runtime_hmac_payloads::issue_im_agent_token(
            "agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78",
            1700000001,
            "abcdef1234567890",
        );
        assert_ne!(a, diff_ts);
        let diff_pid = runtime_hmac_payloads::issue_im_agent_token(
            "agent:00000000-0000-4000-8000-000000000000",
            1700000000,
            "abcdef1234567890",
        );
        assert_ne!(a, diff_pid);
    }

    #[test]
    fn im_agent_request_payload_binds_method_path_and_is_deterministic() {
        // P0 跨端单一源:method+path+pid+ts+nonce 任一变则 payload 变（防跨端点/重放）。
        let a = runtime_hmac_payloads::im_agent_request(
            "GET",
            "/api/v1/im/conversations",
            "agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78",
            1700000000,
            "abcdef1234567890",
        );
        assert_eq!(
            a,
            "im_agent_request:GET:/api/v1/im/conversations:agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78:1700000000:abcdef1234567890"
        );
        // 同输入必同输出
        let b = runtime_hmac_payloads::im_agent_request(
            "GET",
            "/api/v1/im/conversations",
            "agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78",
            1700000000,
            "abcdef1234567890",
        );
        assert_eq!(a, b);
        // method 变 → 变（防跨方法重放）
        let diff_method = runtime_hmac_payloads::im_agent_request(
            "POST",
            "/api/v1/im/conversations",
            "agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78",
            1700000000,
            "abcdef1234567890",
        );
        assert_ne!(a, diff_method);
        // path 变 → 变（防跨端点重放）
        let diff_path = runtime_hmac_payloads::im_agent_request(
            "GET",
            "/api/v1/im/messages",
            "agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78",
            1700000000,
            "abcdef1234567890",
        );
        assert_ne!(a, diff_path);
    }

    #[test]
    fn core_anchors_canonical_is_fixed_order_no_json_and_deterministic() {
        let a = runtime_hmac_payloads::core_anchors_canonical(
            "BS-123",
            "UUID-abc",
            "family=6,model=94,stepping=3",
        );
        // 固定字段序·冒号串·无 JSON（无 `{`/空格/引号）
        assert_eq!(
            a,
            "core_anchors:baseboard=BS-123:system_uuid=UUID-abc:cpu=family=6,model=94,stepping=3"
        );
        assert!(!a.contains('{') && !a.contains('"'));
        // 同输入必同输出（两端单一源重建必稳）
        let b = runtime_hmac_payloads::core_anchors_canonical(
            "BS-123",
            "UUID-abc",
            "family=6,model=94,stepping=3",
        );
        assert_eq!(a, b);
        // 任一锁项变 → canonical 变（篡改任一锁项 → 签名失配）
        assert_ne!(
            a,
            runtime_hmac_payloads::core_anchors_canonical(
                "BS-999",
                "UUID-abc",
                "family=6,model=94,stepping=3"
            )
        );
        assert_ne!(
            a,
            runtime_hmac_payloads::core_anchors_canonical(
                "BS-123",
                "UUID-zzz",
                "family=6,model=94,stepping=3"
            )
        );
        assert_ne!(
            a,
            runtime_hmac_payloads::core_anchors_canonical("BS-123", "UUID-abc", "family=23")
        );
    }

    #[test]
    fn with_core_anchors_appends_suffix_and_round_trips() {
        let base = "1700000000.im_agent_request:GET:/ws:agent:bc7a9f6d:1700000000:nonce";
        let anchors = runtime_hmac_payloads::core_anchors_canonical(
            "BS-123",
            "UUID-abc",
            "family=6,model=94,stepping=3",
        );
        let bound = runtime_hmac_payloads::with_core_anchors(base, &anchors);
        // 后缀以 | 分隔追加；daemon 与基石按同函数重建必字节一致
        assert_eq!(bound, format!("{base}|{anchors}"));
        // 基石侧：base64 decode 出 anchors_canonical 原串后，同函数追加必复现 daemon 所签
        let reconstructed = runtime_hmac_payloads::with_core_anchors(base, &anchors);
        assert_eq!(bound, reconstructed);
        // 不带锚的 signed_payload（B 模式）与带锚的不同 → 验签端必须用对应模式重建
        assert_ne!(bound, base.to_string());
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FleetCommandSummary {
    pub id: String,
    pub organization_id: String,
    pub fleet_id: String,
    pub command_type: String,
    pub payload: serde_json::Value,
    pub status: FleetCommandStatus,
    pub target_agent_ids: Vec<String>,
    pub target_count: usize,
    pub delivered_count: usize,
    pub completed_count: usize,
    pub failed_count: usize,
    pub issued_by: PrincipalRef,
    pub issued_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateFleetCommandRequest {
    pub organization_id: String,
    pub fleet_id: String,
    pub command_type: String,
    pub payload: serde_json::Value,
    pub target_agent_ids: Option<Vec<String>>,
    pub issued_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeCommandReceiptSummary {
    pub id: String,
    pub command_id: String,
    pub organization_id: String,
    pub fleet_id: String,
    pub agent_id: String,
    pub status: RuntimeReceiptStatus,
    pub result: Option<serde_json::Value>,
    pub error: Option<String>,
    pub reported_by: AuditActor,
    pub reported_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// WP-H additive：agent 执行命令期间的工具调用记录（对齐 AgentX WP-B 的 ToolCall）。
/// `arguments` 用 `serde_json::Value` 容纳对象或 JSON 字符串两种产线形态。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ToolCallRef {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub arguments: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeReceiptRequest {
    pub organization_id: String,
    pub fleet_id: String,
    pub command_id: String,
    pub agent_id: String,
    pub status: RuntimeReceiptStatus,
    pub result: Option<serde_json::Value>,
    pub error: Option<String>,
    pub reported_by: PrincipalRef,
    /// WP-H additive（#[serde(default)]，daemon WP-H producer 未填时为空，向后兼容）：
    /// agentic loop 真实产生的工具调用清单。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCallRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeCommandAssignmentSummary {
    pub receipt_id: String,
    pub command_id: String,
    pub organization_id: String,
    pub fleet_id: String,
    pub agent_id: String,
    pub command_type: String,
    pub payload: serde_json::Value,
    pub receipt_status: String,
    pub command_status: FleetCommandStatus,
    pub issued_by: PrincipalRef,
    pub issued_at: DateTime<Utc>,
    pub claimed_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeCommandReceiptReadSummary {
    pub id: String,
    pub command_id: String,
    pub organization_id: String,
    pub fleet_id: String,
    pub agent_id: String,
    pub receipt_status: String,
    pub result: Option<serde_json::Value>,
    pub error: Option<String>,
    pub reported_by: AuditActor,
    pub reported_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeCommandClaimRequest {
    pub organization_id: String,
    pub fleet_id: String,
    pub reported_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeCommandAckRequest {
    pub organization_id: String,
    pub fleet_id: String,
    pub reported_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpaceType {
    Personal,
    Department,
    Project,
    Knowledge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpaceStatus {
    Active,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SpaceSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub space_type: SpaceType,
    pub owner: PrincipalRef,
    pub status: SpaceStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateSpaceRequest {
    pub organization_id: String,
    pub name: String,
    pub space_type: SpaceType,
    pub owner: PrincipalRef,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DocumentStatus {
    Draft,
    Published,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DocumentSummary {
    pub id: String,
    pub organization_id: String,
    pub space_id: String,
    pub title: String,
    pub slug: String,
    pub doc_type: String,
    pub status: DocumentStatus,
    pub content: serde_json::Value,
    pub author: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateDocumentRequest {
    pub organization_id: String,
    pub space_id: String,
    pub title: String,
    pub slug: String,
    pub doc_type: String,
    pub content: serde_json::Value,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DocumentAccessLevel {
    Read,
    Comment,
    Edit,
    Manage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DocumentAclSubjectType {
    Organization,
    Department,
    Role,
    Principal,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DocumentAclEntrySummary {
    pub id: String,
    pub organization_id: String,
    pub document_id: String,
    pub inherited_from_space: bool,
    pub subject_type: DocumentAclSubjectType,
    pub subject_id: String,
    pub access_level: DocumentAccessLevel,
    pub exception: bool,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpsertDocumentAclEntryRequest {
    pub organization_id: String,
    pub subject_type: DocumentAclSubjectType,
    pub subject_id: String,
    pub access_level: DocumentAccessLevel,
    pub exception: bool,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DocumentCommentStatus {
    Open,
    Resolved,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DocumentCommentSummary {
    pub id: String,
    pub organization_id: String,
    pub document_id: String,
    pub parent_comment_id: Option<String>,
    pub body: String,
    pub anchor: Option<String>,
    pub mentions: Vec<PrincipalRef>,
    pub status: DocumentCommentStatus,
    pub created_by: PrincipalRef,
    pub resolved_by: Option<PrincipalRef>,
    pub resolution_note: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AddDocumentCommentRequest {
    pub organization_id: String,
    pub parent_comment_id: Option<String>,
    pub body: String,
    pub anchor: Option<String>,
    pub mentions: Vec<PrincipalRef>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ResolveDocumentCommentRequest {
    pub organization_id: String,
    pub resolved_by: PrincipalRef,
    pub resolution_note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DocumentTemplateStatus {
    Active,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DocumentTemplateSummary {
    pub id: String,
    pub organization_id: String,
    pub space_id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub doc_type: String,
    pub content: serde_json::Value,
    pub status: DocumentTemplateStatus,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateDocumentTemplateRequest {
    pub organization_id: String,
    pub space_id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub doc_type: String,
    pub content: serde_json::Value,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateDocumentFromTemplateRequest {
    pub organization_id: String,
    pub space_id: String,
    pub template_id: String,
    pub title: String,
    pub slug: String,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DocumentCollaborationSessionStatus {
    Active,
    Closed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DocumentCollaborationSessionSummary {
    pub id: String,
    pub organization_id: String,
    pub document_id: String,
    pub session_type: String,
    pub status: DocumentCollaborationSessionStatus,
    pub participants: Vec<PrincipalRef>,
    pub started_by: PrincipalRef,
    pub closed_by: Option<PrincipalRef>,
    pub note: Option<String>,
    pub started_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub closed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct StartDocumentCollaborationSessionRequest {
    pub organization_id: String,
    pub session_type: String,
    pub participants: Vec<PrincipalRef>,
    pub started_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CloseDocumentCollaborationSessionRequest {
    pub organization_id: String,
    pub status: DocumentCollaborationSessionStatus,
    pub closed_by: PrincipalRef,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeArticleStatus {
    Published,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct KnowledgeArticleSummary {
    pub id: String,
    pub organization_id: String,
    pub doc_id: String,
    pub space_id: String,
    pub title: String,
    pub labels: Vec<String>,
    pub status: KnowledgeArticleStatus,
    pub published_by: PrincipalRef,
    pub published_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PublishKnowledgeArticleRequest {
    pub organization_id: String,
    pub doc_id: String,
    pub space_id: String,
    pub labels: Vec<String>,
    pub published_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct KnowledgeCitationRef {
    pub resource_type: String,
    pub resource_id: String,
    pub anchor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct KnowledgeSearchResultSummary {
    pub resource_type: String,
    pub resource_id: String,
    pub title: String,
    pub snippet: Option<String>,
    pub source: String,
    pub score: f64,
    pub citation_refs: Vec<KnowledgeCitationRef>,
    pub is_favorite: bool,
    pub last_visited_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct KnowledgeSearchResponse {
    pub organization_id: String,
    pub query: String,
    pub total: usize,
    pub retrieval_mode: String,
    pub results: Vec<KnowledgeSearchResultSummary>,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct KnowledgeActionSummary {
    pub action_key: String,
    pub label: String,
    pub action_kind: String,
    pub method: String,
    pub target_product: String,
    pub target_endpoint: Option<String>,
    pub target_web_path: String,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
    pub risk_level: String,
    pub source_boundary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct KnowledgeActionsResponse {
    pub organization_id: String,
    pub principal: PrincipalRef,
    pub role: Option<OrganizationMemberRole>,
    pub actions: Vec<KnowledgeActionSummary>,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct KnowledgeReferenceSummary {
    pub id: String,
    pub organization_id: String,
    pub source_type: String,
    pub source_id: String,
    pub target_type: String,
    pub target_id: String,
    pub anchor: Option<String>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateKnowledgeReferenceRequest {
    pub organization_id: String,
    pub source_type: String,
    pub source_id: String,
    pub target_type: String,
    pub target_id: String,
    pub anchor: Option<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct KnowledgeFavoriteSummary {
    pub id: String,
    pub organization_id: String,
    pub resource_type: String,
    pub resource_id: String,
    pub principal: PrincipalRef,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ToggleKnowledgeFavoriteRequest {
    pub organization_id: String,
    pub resource_type: String,
    pub resource_id: String,
    pub principal: PrincipalRef,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct KnowledgeRecentVisitSummary {
    pub id: String,
    pub organization_id: String,
    pub resource_type: String,
    pub resource_id: String,
    pub principal: PrincipalRef,
    pub visit_count: i32,
    pub first_visited_at: DateTime<Utc>,
    pub last_visited_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RecordKnowledgeRecentVisitRequest {
    pub organization_id: String,
    pub resource_type: String,
    pub resource_id: String,
    pub principal: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct KnowledgeQuestionRequest {
    pub organization_id: String,
    pub query: String,
    pub asked_by: PrincipalRef,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct KnowledgeQuestionResponse {
    pub organization_id: String,
    pub query: String,
    pub answer_text: String,
    pub retrieval_mode: String,
    pub citations: Vec<KnowledgeSearchResultSummary>,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EnterpriseAssetType {
    Document,
    File,
    KnowledgeArticle,
    Contract,
    Invoice,
    Ticket,
    CodeRepo,
    Datasource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EnterpriseAssetStatus {
    Active,
    Archived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EnterpriseAssetVisibility {
    Private,
    Space,
    Organization,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EnterpriseAssetSummary {
    pub id: String,
    pub organization_id: String,
    pub space_id: Option<String>,
    pub asset_type: EnterpriseAssetType,
    pub title: String,
    pub description: Option<String>,
    pub owner: PrincipalRef,
    pub responsible: Option<PrincipalRef>,
    pub visibility: EnterpriseAssetVisibility,
    pub acl: Vec<EnterpriseAssetAclEntry>,
    pub inherits_permissions: bool,
    pub version: i32,
    pub checksum: Option<String>,
    pub source: Option<String>,
    pub storage_backend: Option<String>,
    pub sync_status: String,
    pub index_status: String,
    pub audit_status: String,
    pub metadata: serde_json::Value,
    pub status: EnterpriseAssetStatus,
    pub archived_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EnterpriseAssetAclEntry {
    pub principal: PrincipalRef,
    pub permission: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateEnterpriseAssetRequest {
    pub organization_id: String,
    pub space_id: Option<String>,
    pub asset_type: EnterpriseAssetType,
    pub title: String,
    pub description: Option<String>,
    pub owner: PrincipalRef,
    pub responsible: Option<PrincipalRef>,
    pub visibility: EnterpriseAssetVisibility,
    pub acl: Vec<EnterpriseAssetAclEntry>,
    pub inherits_permissions: bool,
    pub checksum: Option<String>,
    pub source: Option<String>,
    pub storage_backend: Option<String>,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateEnterpriseAssetRequest {
    pub organization_id: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub responsible: Option<PrincipalRef>,
    pub visibility: Option<EnterpriseAssetVisibility>,
    pub acl: Option<Vec<EnterpriseAssetAclEntry>>,
    pub inherits_permissions: Option<bool>,
    pub checksum: Option<String>,
    pub sync_status: Option<String>,
    pub index_status: Option<String>,
    pub audit_status: Option<String>,
    pub metadata: Option<serde_json::Value>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ArchiveEnterpriseAssetRequest {
    pub organization_id: String,
    pub archived_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RestoreEnterpriseAssetRequest {
    pub organization_id: String,
    pub restored_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EnterpriseAssetFolderSummary {
    pub id: String,
    pub organization_id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub path: String,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateEnterpriseAssetFolderRequest {
    pub organization_id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EnterpriseAssetStorageGrantKind {
    Upload,
    Download,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EnterpriseAssetStorageGrantSummary {
    pub id: String,
    pub organization_id: String,
    pub asset_id: String,
    pub grant_kind: EnterpriseAssetStorageGrantKind,
    pub storage_backend: String,
    pub object_key: String,
    pub checksum: Option<String>,
    pub size_bytes: Option<i64>,
    pub authorization_ref: String,
    pub expires_at: DateTime<Utc>,
    pub granted_to: PrincipalRef,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RequestEnterpriseAssetStorageGrantRequest {
    pub organization_id: String,
    pub grant_kind: EnterpriseAssetStorageGrantKind,
    pub storage_backend: String,
    pub object_key: String,
    pub checksum: Option<String>,
    pub size_bytes: Option<i64>,
    pub expires_in_seconds: Option<i64>,
    pub granted_to: PrincipalRef,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EnterpriseAssetVersionSummary {
    pub id: String,
    pub organization_id: String,
    pub asset_id: String,
    pub version: i32,
    pub storage_backend: String,
    pub object_key: String,
    pub checksum: String,
    pub size_bytes: i64,
    pub part_count: i32,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateEnterpriseAssetVersionRequest {
    pub organization_id: String,
    pub storage_backend: String,
    pub object_key: String,
    pub checksum: String,
    pub size_bytes: i64,
    pub part_count: i32,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EnterpriseAssetPreviewStatus {
    Queued,
    Processing,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EnterpriseAssetPreviewJobSummary {
    pub id: String,
    pub organization_id: String,
    pub asset_id: String,
    pub preview_type: String,
    pub status: EnterpriseAssetPreviewStatus,
    pub output_ref: Option<String>,
    pub error_code: Option<String>,
    pub requested_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RequestEnterpriseAssetPreviewJobRequest {
    pub organization_id: String,
    pub preview_type: String,
    pub requested_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UnifiedAssetKind {
    Document,
    File,
    KnowledgeArticle,
    Contract,
    Invoice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UnifiedAssetStatus {
    Draft,
    Active,
    Archived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UnifiedAssetPermission {
    Read,
    Write,
    Share,
    Admin,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedAssetSpaceSummary {
    pub space_id: String,
    pub organization_id: String,
    pub name: String,
    pub space_kind: String,
    pub owner: PrincipalRef,
    pub inherits_permissions: bool,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateUnifiedAssetSpaceRequest {
    pub organization_id: String,
    pub space_id: Option<String>,
    pub name: String,
    pub space_kind: String,
    pub owner: PrincipalRef,
    pub inherits_permissions: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateUnifiedAssetSpaceRequest {
    pub organization_id: String,
    pub name: Option<String>,
    pub space_kind: Option<String>,
    pub owner: Option<PrincipalRef>,
    pub inherits_permissions: Option<bool>,
    pub status: Option<String>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedAssetAclSummary {
    pub acl_id: String,
    pub organization_id: String,
    pub asset_id: Option<String>,
    pub space_id: Option<String>,
    pub principal: PrincipalRef,
    pub permission: UnifiedAssetPermission,
    pub inherited: bool,
    pub inherits_to_children: bool,
    pub source_acl_id: Option<String>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GrantUnifiedAssetAclRequest {
    pub organization_id: String,
    pub acl_id: Option<String>,
    pub asset_id: Option<String>,
    pub space_id: Option<String>,
    pub principal: PrincipalRef,
    pub permission: UnifiedAssetPermission,
    pub inherited: Option<bool>,
    pub inherits_to_children: Option<bool>,
    pub source_acl_id: Option<String>,
    pub granted_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RevokeUnifiedAssetAclRequest {
    pub organization_id: String,
    pub revoked_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedAssetSummary {
    pub asset_id: String,
    pub organization_id: String,
    pub asset_kind: UnifiedAssetKind,
    pub space_id: Option<String>,
    pub owner_principal_id: String,
    pub title: String,
    pub status: UnifiedAssetStatus,
    pub version: i32,
    pub checksum: Option<String>,
    pub source: Option<String>,
    pub storage_ref: Option<String>,
    pub sync_status: String,
    pub index_status: String,
    pub audit_status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateUnifiedAssetRequest {
    pub organization_id: String,
    pub asset_id: Option<String>,
    pub asset_kind: UnifiedAssetKind,
    pub space_id: Option<String>,
    pub owner_principal_id: String,
    pub title: String,
    pub status: Option<UnifiedAssetStatus>,
    pub checksum: Option<String>,
    pub source: Option<String>,
    pub storage_ref: Option<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateUnifiedAssetRequest {
    pub organization_id: String,
    pub title: Option<String>,
    pub status: Option<UnifiedAssetStatus>,
    pub checksum: Option<String>,
    pub source: Option<String>,
    pub storage_ref: Option<String>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedAssetContentVersionSummary {
    pub version_id: String,
    pub organization_id: String,
    pub asset_id: String,
    pub version: i32,
    pub title: String,
    pub body: String,
    pub content_format: String,
    pub checksum: Option<String>,
    pub source: Option<String>,
    pub storage_ref: Option<String>,
    pub status: UnifiedAssetStatus,
    pub created_by_principal_id: String,
    pub created_by_principal_type: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeLibraryAssetSummary {
    pub asset: UnifiedAssetSummary,
    pub version: UnifiedAssetContentVersionSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateKnowledgeLibraryAssetRequest {
    pub organization_id: String,
    pub asset_id: Option<String>,
    pub asset_kind: UnifiedAssetKind,
    pub space_id: Option<String>,
    pub owner_principal_id: String,
    pub title: String,
    pub body: String,
    pub content_format: String,
    pub checksum: Option<String>,
    pub source: Option<String>,
    pub storage_ref: Option<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateKnowledgeLibraryAssetRequest {
    pub organization_id: String,
    pub title: Option<String>,
    pub body: Option<String>,
    pub content_format: Option<String>,
    pub checksum: Option<String>,
    pub source: Option<String>,
    pub storage_ref: Option<String>,
    pub status: Option<UnifiedAssetStatus>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContractAssetLifecycleStatus {
    Draft,
    Active,
    Expired,
    Terminated,
    Archived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum InvoiceAssetLifecycleStatus {
    Draft,
    Issued,
    Approved,
    Paid,
    Void,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ContractAssetRecordSummary {
    pub contract_record_id: String,
    pub organization_id: String,
    pub asset_id: String,
    pub counterparty_name: String,
    pub amount_cents: i64,
    pub currency: String,
    pub lifecycle_status: ContractAssetLifecycleStatus,
    pub effective_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub approval_binding_ref: Option<String>,
    pub reminder_at: Option<DateTime<Utc>>,
    pub created_by_principal_id: String,
    pub created_by_principal_type: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ContractAssetSummary {
    pub asset: UnifiedAssetSummary,
    pub record: ContractAssetRecordSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateContractAssetRequest {
    pub organization_id: String,
    pub asset_id: Option<String>,
    pub space_id: Option<String>,
    pub owner_principal_id: String,
    pub title: String,
    pub counterparty_name: String,
    pub amount_cents: i64,
    pub currency: String,
    pub lifecycle_status: ContractAssetLifecycleStatus,
    pub effective_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub approval_binding_ref: Option<String>,
    pub reminder_at: Option<DateTime<Utc>>,
    pub checksum: Option<String>,
    pub source: Option<String>,
    pub storage_ref: Option<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateContractAssetRequest {
    pub organization_id: String,
    pub title: Option<String>,
    pub counterparty_name: Option<String>,
    pub amount_cents: Option<i64>,
    pub currency: Option<String>,
    pub lifecycle_status: Option<ContractAssetLifecycleStatus>,
    pub effective_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub approval_binding_ref: Option<String>,
    pub reminder_at: Option<DateTime<Utc>>,
    pub checksum: Option<String>,
    pub source: Option<String>,
    pub storage_ref: Option<String>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct InvoiceAssetRecordSummary {
    pub invoice_record_id: String,
    pub organization_id: String,
    pub asset_id: String,
    pub contract_asset_id: Option<String>,
    pub invoice_number: String,
    pub issuer_name: String,
    pub counterparty_name: String,
    pub amount_cents: i64,
    pub tax_amount_cents: Option<i64>,
    pub currency: String,
    pub lifecycle_status: InvoiceAssetLifecycleStatus,
    pub issued_at: Option<DateTime<Utc>>,
    pub due_at: Option<DateTime<Utc>>,
    pub paid_at: Option<DateTime<Utc>>,
    pub approval_binding_ref: Option<String>,
    pub ocr_result_ref: Option<String>,
    pub created_by_principal_id: String,
    pub created_by_principal_type: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct InvoiceAssetSummary {
    pub asset: UnifiedAssetSummary,
    pub record: InvoiceAssetRecordSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateInvoiceAssetRequest {
    pub organization_id: String,
    pub asset_id: Option<String>,
    pub space_id: Option<String>,
    pub owner_principal_id: String,
    pub title: String,
    pub invoice_number: String,
    pub issuer_name: String,
    pub counterparty_name: String,
    pub contract_asset_id: Option<String>,
    pub amount_cents: i64,
    pub tax_amount_cents: Option<i64>,
    pub currency: String,
    pub lifecycle_status: InvoiceAssetLifecycleStatus,
    pub issued_at: Option<DateTime<Utc>>,
    pub due_at: Option<DateTime<Utc>>,
    pub paid_at: Option<DateTime<Utc>>,
    pub approval_binding_ref: Option<String>,
    pub ocr_result_ref: Option<String>,
    pub checksum: Option<String>,
    pub source: Option<String>,
    pub storage_ref: Option<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInvoiceAssetRequest {
    pub organization_id: String,
    pub title: Option<String>,
    pub contract_asset_id: Option<String>,
    pub invoice_number: Option<String>,
    pub issuer_name: Option<String>,
    pub counterparty_name: Option<String>,
    pub amount_cents: Option<i64>,
    pub tax_amount_cents: Option<i64>,
    pub currency: Option<String>,
    pub lifecycle_status: Option<InvoiceAssetLifecycleStatus>,
    pub issued_at: Option<DateTime<Utc>>,
    pub due_at: Option<DateTime<Utc>>,
    pub paid_at: Option<DateTime<Utc>>,
    pub approval_binding_ref: Option<String>,
    pub ocr_result_ref: Option<String>,
    pub checksum: Option<String>,
    pub source: Option<String>,
    pub storage_ref: Option<String>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentCredentialSummary {
    pub id: String,
    pub organization_id: String,
    pub agent_id: String,
    pub api_key: String,
    pub status: AgentCredentialStatus,
    pub created_at: DateTime<Utc>,
    pub rotated_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProvisionAgentCredentialRequest {
    pub agent_id: String,
    pub provisioned_by: PrincipalRef,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RotateAgentCredentialRequest {
    pub rotated_by: PrincipalRef,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RevokeAgentCredentialRequest {
    pub revoked_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DecommissionAgentRequest {
    pub decommissioned_by: PrincipalRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DecommissionAgentResult {
    pub agin: String,
    pub deleted_principal: bool,
    pub deleted_agin: bool,
    pub deleted_dedup: bool,
    pub revoked_credentials: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentXSetupBootstrap {
    pub credential_ref: String,
    pub endpoint: String,
    pub organization_id: String,
    pub agent_id: String,
    pub install_command: String,
    pub register_command: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProvisionedAgentCredentialResponse {
    pub credential: AgentCredentialSummary,
    pub api_secret: String,
    pub agentx_setup: AgentXSetupBootstrap,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateControlledSecretRequest {
    pub label: String,
    pub secret_kind: String,
    pub plaintext_secret: String,
    pub created_by: PrincipalRef,
    #[serde(default)]
    pub target_ref: Option<String>,
    #[serde(default)]
    pub scope: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RotateControlledSecretRequest {
    pub plaintext_secret: String,
    pub rotated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RevokeControlledSecretRequest {
    pub revoked_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct GrantControlledSecretRequest {
    pub runtime_agent_id: String,
    pub capability_id: String,
    pub granted_by: PrincipalRef,
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub scope: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ControlledSecretResponse {
    pub id: String,
    pub organization_id: String,
    pub label: String,
    pub secret_kind: String,
    pub credential_ref: String,
    pub status: String,
    pub secret_hash: String,
    pub created_at: DateTime<Utc>,
    pub secret_policy: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ControlledSecretGrantResponse {
    pub grant_id: String,
    pub organization_id: String,
    pub controlled_secret_id: String,
    pub credential_ref: String,
    pub runtime_agent_id: String,
    pub capability_id: String,
    pub status: String,
    pub granted_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub audit_event: ControlledSecretAuditEvent,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ControlledSecretHandoffRequest {
    pub runtime_agent_id: String,
    pub capability_id: String,
    pub requested_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ControlledSecretHandoffResponse {
    pub credential_ref: String,
    pub materialization_id: String,
    pub secret_kind: String,
    pub secret_material: String,
    pub secret_hash: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub audit_event: ControlledSecretAuditEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderCredentialErrorCode {
    InvalidCredentialRef,
    PlaintextSecretRejected,
    ControlledSecretNotFound,
    ControlledSecretRevoked,
    ControlledSecretGrantMissing,
    ControlledSecretGrantExpired,
    VaultLocked,
    VaultMaterializationFailed,
    ProviderUnsupported,
    ProviderBlocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ControlledSecretAuditEvent {
    ControlledSecretCreated,
    ControlledSecretRotated,
    ControlledSecretRevoked,
    ControlledSecretGranted,
    ControlledSecretMaterialized,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LlmProviderCapabilityConfig {
    pub provider_id: String,
    pub model: String,
    pub base_url: String,
    pub credential_ref: String,
    pub max_tokens: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct NaturalLanguageRunInput {
    pub run_id: String,
    pub input: String,
    pub context: serde_json::Value,
    pub principal: PrincipalRef,
    pub allowed_capabilities: Vec<String>,
    pub risk_profile: String,
    pub plan_mode: String,
    pub approval_requirement: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CapabilityPlanStep {
    pub step_id: String,
    pub capability_id: String,
    pub action_class: String,
    pub safety_declaration: serde_json::Value,
    pub params: serde_json::Value,
    pub requires_approval: bool,
    pub policy_reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct NaturalLanguageCapabilityPlan {
    pub run_id: String,
    pub planner: String,
    pub steps: Vec<CapabilityPlanStep>,
    pub receipt_refs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AppPermissionScope {
    pub principal_ids: Vec<String>,
    pub role_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AppPermissionGrantSummary {
    pub id: String,
    pub organization_id: String,
    pub app_id: String,
    pub permissions: Vec<String>,
    pub scope: AppPermissionScope,
    pub status: AppPermissionGrantStatus,
    pub granted_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct GrantAppPermissionRequest {
    pub organization_id: String,
    pub app_id: String,
    pub permissions: Vec<String>,
    pub scope: AppPermissionScope,
    pub granted_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RevokeAppPermissionGrantRequest {
    pub revoked_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AppPermissionGrantStatus {
    Active,
    Revoked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentCredentialStatus {
    Active,
    Revoked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SellableProductLine {
    #[serde(rename = "ENTERPRISE_OS")]
    EnterpriseOs,
    #[serde(rename = "IM")]
    Im,
    #[serde(rename = "ECOMM")]
    Ecomm,
    #[serde(rename = "AGENTX")]
    Agentx,
}

impl SellableProductLine {
    pub fn stable_code(self) -> &'static str {
        match self {
            SellableProductLine::EnterpriseOs => "ENTERPRISE_OS",
            SellableProductLine::Im => "IM",
            SellableProductLine::Ecomm => "ECOMM",
            SellableProductLine::Agentx => "AGENTX",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OrganizationMemberRole {
    Owner,
    Admin,
    Member,
    Agent,
    Viewer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OrganizationMemberStatus {
    Active,
    Invited,
    Removed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct OrganizationMemberSummary {
    pub id: String,
    pub organization_id: String,
    pub principal: PrincipalRef,
    pub role: OrganizationMemberRole,
    pub status: OrganizationMemberStatus,
    pub joined_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AddOrganizationMemberRequest {
    pub principal: PrincipalRef,
    pub role: Option<OrganizationMemberRole>,
    pub invited_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ImportOrganizationMemberRow {
    pub principal: PrincipalRef,
    pub role: Option<OrganizationMemberRole>,
    pub status: Option<OrganizationMemberStatus>,
    pub employee_number: Option<String>,
    pub department_id: Option<String>,
    pub position: Option<String>,
    pub job_position_id: Option<String>,
    pub metadata: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ImportOrganizationMembersRequest {
    pub organization_id: String,
    pub rows: Vec<ImportOrganizationMemberRow>,
    pub imported_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct OrganizationMembersImportSummary {
    pub organization_id: String,
    pub requested_count: usize,
    pub created_members: usize,
    pub created_profiles: usize,
    pub skipped_existing_members: usize,
    pub imported_at: DateTime<Utc>,
    pub members: Vec<OrganizationMemberSummary>,
    pub employee_profiles: Vec<EmployeeProfileSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MemberDirectoryExportSummary {
    pub organization_id: String,
    pub export_format: String,
    pub row_count: usize,
    pub generated_at: DateTime<Utc>,
    pub members: Vec<OrganizationMemberSummary>,
    pub employee_profiles: Vec<EmployeeProfileSummary>,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Rejected,
    Withdrawn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalActionDecision {
    Approve,
    Reject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStepStatus {
    Pending,
    Waiting,
    Approved,
    Rejected,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalTemplateStatus {
    Active,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ApprovalSummary {
    pub id: String,
    pub organization_id: String,
    pub title: String,
    pub template_id: String,
    pub template_key: String,
    pub template_version: i32,
    pub status: ApprovalStatus,
    pub applicant: PrincipalRef,
    pub approver_chain: Vec<PrincipalRef>,
    pub current_step_index: usize,
    pub current_approver: PrincipalRef,
    pub form_data: serde_json::Value,
    pub template_snapshot: ApprovalTemplateSnapshot,
    pub form_schema_snapshot: Option<serde_json::Value>,
    pub decision_comment: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ApprovalTemplateStep {
    pub step_index: usize,
    pub approver: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ApprovalTemplateSnapshot {
    pub template_id: String,
    pub template_key: String,
    pub template_version: i32,
    pub name: String,
    pub steps: Vec<ApprovalTemplateStep>,
    pub captured_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ApprovalTemplateSummary {
    pub id: String,
    pub organization_id: String,
    pub template_id: String,
    pub template_key: String,
    pub template_version: i32,
    pub name: String,
    pub status: ApprovalTemplateStatus,
    pub steps: Vec<ApprovalTemplateStep>,
    pub form_schema: Option<serde_json::Value>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub archived_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateApprovalTemplateRequest {
    pub organization_id: String,
    pub template_key: String,
    pub name: String,
    pub steps: Vec<ApprovalTemplateStep>,
    pub form_schema: Option<serde_json::Value>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateApprovalTemplateRequest {
    pub organization_id: String,
    pub name: String,
    pub steps: Vec<ApprovalTemplateStep>,
    pub form_schema: Option<serde_json::Value>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ArchiveApprovalTemplateRequest {
    pub organization_id: String,
    pub archived_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RestoreApprovalTemplateVersionRequest {
    pub organization_id: String,
    pub restored_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ApprovalListResponse {
    pub items: Vec<ApprovalSummary>,
    pub total: usize,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ApprovalStepSummary {
    pub id: String,
    pub approval_id: String,
    pub organization_id: String,
    pub step_index: usize,
    pub approver: PrincipalRef,
    pub status: ApprovalStepStatus,
    pub comment: Option<String>,
    pub acted_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateApprovalRequest {
    pub organization_id: String,
    pub title: String,
    pub template_key: String,
    pub form_data: serde_json::Value,
    pub approver: Option<PrincipalRef>,
    pub approvers: Option<Vec<PrincipalRef>>,
    pub submitted_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ApprovalActionRequest {
    pub action: ApprovalActionDecision,
    pub comment: Option<String>,
    pub acted_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct TransferApprovalRequest {
    pub organization_id: String,
    pub transferred_to: PrincipalRef,
    pub comment: Option<String>,
    pub acted_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AddApprovalSignRequest {
    pub organization_id: String,
    pub added_approver: PrincipalRef,
    pub comment: Option<String>,
    pub acted_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AddApprovalCommentRequest {
    pub organization_id: String,
    pub body: String,
    pub evidence_refs: Vec<String>,
    pub author: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ApprovalCommentSummary {
    pub id: String,
    pub approval_id: String,
    pub organization_id: String,
    pub body: String,
    pub evidence_refs: Vec<String>,
    pub author: PrincipalRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AttachApprovalEvidenceRequest {
    pub organization_id: String,
    pub evidence_type: String,
    pub title: String,
    pub uri: String,
    pub checksum: Option<String>,
    pub metadata: serde_json::Value,
    pub submitted_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ApprovalEvidenceSummary {
    pub id: String,
    pub approval_id: String,
    pub organization_id: String,
    pub evidence_type: String,
    pub title: String,
    pub uri: String,
    pub checksum: Option<String>,
    pub metadata: serde_json::Value,
    pub submitted_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WithdrawApprovalRequest {
    pub withdrawn_by: PrincipalRef,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ApprovalTimelineEntry {
    pub id: String,
    pub approval_id: String,
    pub action: AuditAction,
    pub actor: AuditActor,
    pub resource_type: AuditResource,
    pub resource_id: String,
    pub organization_id: Option<String>,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TodoSourceType {
    Approval,
    Meeting,
    LeaveRequest,
    AttendanceAdjustment,
    TripRequest,
    OvertimeRequest,
    EmailDraft,
    ExpenseClaim,
    ProcurementRequest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Open,
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct TodoSummary {
    pub id: String,
    pub organization_id: String,
    pub owner: PrincipalRef,
    pub source_type: TodoSourceType,
    pub source_id: String,
    pub title: String,
    pub status: TodoStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotificationChannel {
    InApp,
    Desktop,
    MobilePush,
    Email,
    Webhook,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotificationEventType {
    TodoGenerated,
    TodoCompleted,
    TodoCancelled,
    ApprovalSubmitted,
    ApprovalReminded,
    ApprovalAdvanced,
    ApprovalApproved,
    ApprovalRejected,
    ApprovalWithdrawn,
    ApprovalTransferred,
    ApprovalSignAdded,
    ApprovalCommentAdded,
    ApprovalEvidenceAttached,
    RuntimeCommandFailed,
    DeploymentHeartbeatMissing,
    LicenseWarning,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct NotificationChannelPreference {
    pub channel: NotificationChannel,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct NotificationQuietHours {
    pub timezone: String,
    pub start: String,
    pub end: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct NotificationPreferenceSummary {
    pub organization_id: String,
    pub principal: PrincipalRef,
    pub channels: Vec<NotificationChannelPreference>,
    pub muted_event_types: Vec<NotificationEventType>,
    pub quiet_hours: Option<NotificationQuietHours>,
    pub updated_by: PrincipalRef,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateNotificationPreferencesRequest {
    pub organization_id: String,
    pub principal: PrincipalRef,
    pub channels: Vec<NotificationChannelPreference>,
    pub muted_event_types: Vec<NotificationEventType>,
    pub quiet_hours: Option<NotificationQuietHours>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotificationDeliveryStatus {
    Queued,
    Delivered,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct NotificationEventSummary {
    pub id: String,
    pub organization_id: String,
    pub recipient: PrincipalRef,
    pub event_type: NotificationEventType,
    pub channels: Vec<NotificationChannel>,
    pub source_type: String,
    pub source_id: String,
    pub title: String,
    pub body: String,
    pub status: NotificationDeliveryStatus,
    pub created_by: PrincipalRef,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub delivered_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DepartmentStatus {
    Active,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DepartmentSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub manager: Option<PrincipalRef>,
    pub status: DepartmentStatus,
    pub member_count: usize,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateDepartmentRequest {
    pub organization_id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub manager: Option<PrincipalRef>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MoveDepartmentRequest {
    pub organization_id: String,
    pub parent_id: Option<String>,
    pub moved_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct JobPositionSummary {
    pub id: String,
    pub organization_id: String,
    pub title: String,
    pub job_family: Option<String>,
    pub job_level: Option<String>,
    pub rank_order: i32,
    pub description: Option<String>,
    pub status: String,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateJobPositionRequest {
    pub organization_id: String,
    pub title: String,
    pub job_family: Option<String>,
    pub job_level: Option<String>,
    pub rank_order: Option<i32>,
    pub description: Option<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ReportingLineSummary {
    pub id: String,
    pub organization_id: String,
    pub employee: PrincipalRef,
    pub manager: PrincipalRef,
    pub relationship_type: String,
    pub status: String,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SetReportingLineRequest {
    pub organization_id: String,
    pub employee: PrincipalRef,
    pub manager: PrincipalRef,
    pub relationship_type: Option<String>,
    pub set_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct OrgReportingTreeNode {
    pub principal: PrincipalRef,
    pub employee_profile: Option<EmployeeProfileSummary>,
    pub manager: Option<PrincipalRef>,
    pub direct_reports: Vec<PrincipalRef>,
    pub external_contacts: Vec<ExternalContactSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct OrgDirectoryGraphSummary {
    pub organization_id: String,
    pub generated_at: DateTime<Utc>,
    pub members: Vec<OrganizationMemberSummary>,
    pub departments: Vec<DepartmentSummary>,
    pub job_positions: Vec<JobPositionSummary>,
    pub employee_profiles: Vec<EmployeeProfileSummary>,
    pub reporting_lines: Vec<ReportingLineSummary>,
    pub external_contacts: Vec<ExternalContactSummary>,
    pub nodes: Vec<OrgReportingTreeNode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CalendarEventVisibility {
    Default,
    Private,
    Public,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CalendarEventSummary {
    pub id: String,
    pub organization_id: String,
    pub title: String,
    pub description: Option<String>,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub time_zone: String,
    pub recurrence_rule: Option<String>,
    pub recurrence_parent_id: Option<String>,
    pub linked_task_id: Option<String>,
    pub linked_meeting_id: Option<String>,
    pub location: Option<String>,
    pub visibility: CalendarEventVisibility,
    pub organizer: PrincipalRef,
    pub attendees: Vec<PrincipalRef>,
    pub reminder_minutes: Option<i32>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateCalendarEventRequest {
    pub organization_id: String,
    pub title: String,
    pub description: Option<String>,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub time_zone: Option<String>,
    pub recurrence_rule: Option<String>,
    pub linked_task_id: Option<String>,
    pub linked_meeting_id: Option<String>,
    pub location: Option<String>,
    pub visibility: Option<CalendarEventVisibility>,
    pub attendees: Vec<PrincipalRef>,
    pub reminder_minutes: Option<i32>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CalendarBusySlotSummary {
    pub principal: PrincipalRef,
    pub event_id: String,
    pub title: String,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub time_zone: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CalendarFreeBusyResponse {
    pub organization_id: String,
    pub range_start: DateTime<Utc>,
    pub range_end: DateTime<Utc>,
    pub principals: Vec<PrincipalRef>,
    pub busy_slots: Vec<CalendarBusySlotSummary>,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CalendarEventInstancesResponse {
    pub organization_id: String,
    pub source_event_id: String,
    pub range_start: DateTime<Utc>,
    pub range_end: DateTime<Utc>,
    pub instances: Vec<CalendarEventSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MeetingStatus {
    Scheduled,
    InProgress,
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MeetingAdmissionStatus {
    Waiting,
    Admitted,
    Denied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MeetingAdmissionDecision {
    Admit,
    Deny,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MeetingAdmissionSummary {
    pub id: String,
    pub meeting_id: String,
    pub organization_id: String,
    pub principal: PrincipalRef,
    pub status: MeetingAdmissionStatus,
    pub requested_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
    pub decided_by: Option<PrincipalRef>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MeetingSummary {
    pub id: String,
    pub organization_id: String,
    pub title: String,
    pub calendar_event_id: Option<String>,
    pub meeting_room_id: Option<String>,
    pub status: MeetingStatus,
    pub organizer: PrincipalRef,
    pub participants: Vec<PrincipalRef>,
    pub waiting_room_enabled: bool,
    pub internal_only: bool,
    pub checkin_count: usize,
    pub minutes_doc_id: Option<String>,
    pub extracted_task_ids: Vec<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateMeetingRequest {
    pub organization_id: String,
    pub title: String,
    pub calendar_event_id: Option<String>,
    pub meeting_room_id: Option<String>,
    pub participants: Vec<PrincipalRef>,
    pub waiting_room_enabled: Option<bool>,
    pub internal_only: Option<bool>,
    pub organized_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MeetingCheckinRequest {
    pub checked_in_by: PrincipalRef,
    pub idempotency_key: String,
    pub checkin_method: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MeetingCheckinSummary {
    pub id: String,
    pub meeting_id: String,
    pub organization_id: String,
    pub checked_in_by: PrincipalRef,
    pub idempotency_key: String,
    pub checkin_method: String,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub checked_in_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MeetingMinutesTaskInput {
    pub title: String,
    pub assignee: Option<PrincipalRef>,
    pub priority: Option<TaskPriority>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MeetingMinutesRequest {
    pub doc_id: String,
    pub published_by: PrincipalRef,
    pub minutes_text: Option<String>,
    pub extract_action_items: Option<bool>,
    #[serde(default)]
    pub action_items: Vec<MeetingMinutesTaskInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ResolveMeetingAdmissionRequest {
    pub organization_id: String,
    pub decision: MeetingAdmissionDecision,
    pub decided_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MeetingCollaborationKind {
    Recording,
    Whiteboard,
    ScreenShare,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MeetingCollaborationStatus {
    Active,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MeetingCollaborationSessionSummary {
    pub id: String,
    pub meeting_id: String,
    pub organization_id: String,
    pub kind: MeetingCollaborationKind,
    pub status: MeetingCollaborationStatus,
    pub provider: String,
    pub provider_session_id: Option<String>,
    pub artifact_url: Option<String>,
    pub checksum_sha256: Option<String>,
    pub evidence_refs: Vec<String>,
    pub started_by: PrincipalRef,
    pub completed_by: Option<PrincipalRef>,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct StartMeetingCollaborationSessionRequest {
    pub organization_id: String,
    pub kind: MeetingCollaborationKind,
    pub provider: String,
    pub provider_session_id: Option<String>,
    pub started_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CompleteMeetingCollaborationSessionRequest {
    pub organization_id: String,
    pub status: MeetingCollaborationStatus,
    pub artifact_url: Option<String>,
    pub checksum_sha256: Option<String>,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
    pub completed_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MeetingRoomStatus {
    Available,
    Occupied,
    Maintenance,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MeetingRoomSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub capacity: i32,
    pub location: Option<String>,
    pub equipment: Vec<String>,
    pub status: MeetingRoomStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateMeetingRoomRequest {
    pub organization_id: String,
    pub name: String,
    pub capacity: i32,
    pub location: Option<String>,
    pub equipment: Vec<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BookingStatus {
    Pending,
    Confirmed,
    Cancelled,
    Completed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MeetingRoomBookingSummary {
    pub id: String,
    pub organization_id: String,
    pub meeting_room_id: String,
    pub meeting_id: Option<String>,
    pub booker: PrincipalRef,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub status: BookingStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MeetingRoomBookingConflictSummary {
    pub booking_id: String,
    pub meeting_id: Option<String>,
    pub status: BookingStatus,
    pub booker: PrincipalRef,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MeetingRoomAvailabilitySummary {
    pub organization_id: String,
    pub meeting_room_id: String,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub available: bool,
    pub conflicts: Vec<MeetingRoomBookingConflictSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateMeetingRoomBookingRequest {
    pub organization_id: String,
    pub meeting_room_id: String,
    pub meeting_id: Option<String>,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub booked_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnnouncementStatus {
    Published,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AnnouncementSummary {
    pub id: String,
    pub organization_id: String,
    pub title: String,
    pub content: serde_json::Value,
    pub scope_department_ids: Vec<String>,
    pub status: AnnouncementStatus,
    pub published_by: PrincipalRef,
    pub read_count: usize,
    pub published_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PublishAnnouncementRequest {
    pub organization_id: String,
    pub title: String,
    pub content: serde_json::Value,
    pub scope_department_ids: Vec<String>,
    pub published_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ConfirmAnnouncementReadRequest {
    pub confirmed_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AnnouncementReadSummary {
    pub id: String,
    pub announcement_id: String,
    pub organization_id: String,
    pub reader: PrincipalRef,
    pub read_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReportFrequency {
    Daily,
    Weekly,
    Monthly,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ReportTemplateSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub frequency: ReportFrequency,
    pub form_schema: Option<serde_json::Value>,
    pub status: ApprovalTemplateStatus,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateReportTemplateRequest {
    pub organization_id: String,
    pub name: String,
    pub frequency: ReportFrequency,
    pub form_schema: Option<serde_json::Value>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReportStatus {
    Draft,
    Submitted,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ReportSummary {
    pub id: String,
    pub organization_id: String,
    pub template_id: String,
    pub title: String,
    pub content: serde_json::Value,
    pub status: ReportStatus,
    pub submitted_by: PrincipalRef,
    pub period_start: DateTime<Utc>,
    pub period_end: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SubmitReportRequest {
    pub organization_id: String,
    pub template_id: String,
    pub title: String,
    pub content: serde_json::Value,
    pub period_start: DateTime<Utc>,
    pub period_end: DateTime<Utc>,
    pub submitted_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BiDashboardStatus {
    Active,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BiDashboardSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub description: Option<String>,
    pub owner: PrincipalRef,
    pub layout: serde_json::Value,
    pub source_metric_ids: Vec<String>,
    pub status: BiDashboardStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateBiDashboardRequest {
    pub organization_id: String,
    pub name: String,
    pub description: Option<String>,
    pub owner: PrincipalRef,
    pub layout: serde_json::Value,
    pub source_metric_ids: Vec<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BiMetricStatus {
    Active,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BiMetricDefinitionSummary {
    pub id: String,
    pub organization_id: String,
    pub key: String,
    pub name: String,
    pub description: Option<String>,
    pub datasource_id: Option<String>,
    pub query_template: String,
    pub unit: Option<String>,
    pub aggregation: String,
    pub masking_policy: serde_json::Value,
    pub status: BiMetricStatus,
    pub owner: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateBiMetricDefinitionRequest {
    pub organization_id: String,
    pub key: String,
    pub name: String,
    pub description: Option<String>,
    pub datasource_id: Option<String>,
    pub query_template: String,
    pub unit: Option<String>,
    pub aggregation: String,
    pub masking_policy: Option<serde_json::Value>,
    pub owner: PrincipalRef,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BiQueryExecutionStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Blocked,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BiQueryExecutionSummary {
    pub id: String,
    pub organization_id: String,
    pub datasource_id: String,
    pub metric_id: Option<String>,
    pub query_text: String,
    pub parameters: serde_json::Value,
    pub status: BiQueryExecutionStatus,
    pub requested_by: PrincipalRef,
    pub row_limit: i32,
    pub masked_fields: Vec<String>,
    pub result_preview: serde_json::Value,
    pub row_count: Option<i64>,
    pub evidence_refs: Vec<String>,
    pub error_message: Option<String>,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RequestBiQueryExecutionRequest {
    pub organization_id: String,
    pub datasource_id: String,
    pub metric_id: Option<String>,
    pub query_text: String,
    pub parameters: Option<serde_json::Value>,
    pub row_limit: Option<i32>,
    pub masked_fields: Vec<String>,
    pub requested_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CompleteBiQueryExecutionRequest {
    pub organization_id: String,
    pub status: BiQueryExecutionStatus,
    pub result_preview: Option<serde_json::Value>,
    pub row_count: Option<i64>,
    pub evidence_refs: Vec<String>,
    pub error_message: Option<String>,
    pub completed_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BiExportRequestStatus {
    PendingApproval,
    Approved,
    Rejected,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BiExportRequestSummary {
    pub id: String,
    pub organization_id: String,
    pub query_execution_id: String,
    pub export_approval_id: String,
    pub format: String,
    pub status: BiExportRequestStatus,
    pub requested_by: PrincipalRef,
    pub reason: Option<String>,
    pub masked_fields: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RequestBiExportRequest {
    pub organization_id: String,
    pub query_execution_id: String,
    pub format: String,
    pub reason: Option<String>,
    pub masked_fields: Vec<String>,
    pub requested_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BiAnalyticsReportResponse {
    pub organization_id: String,
    pub dashboards: Vec<BiDashboardSummary>,
    pub metrics: Vec<BiMetricDefinitionSummary>,
    pub recent_query_executions: Vec<BiQueryExecutionSummary>,
    pub export_requests: Vec<BiExportRequestSummary>,
    pub business_summary: serde_json::Value,
    pub people_summary: serde_json::Value,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EmployeeStatus {
    Active,
    OnLeave,
    Offboarded,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EmployeeProfileSummary {
    pub id: String,
    pub organization_id: String,
    pub principal: PrincipalRef,
    pub employee_number: Option<String>,
    pub department_id: Option<String>,
    pub position: Option<String>,
    pub hire_date: Option<DateTime<Utc>>,
    pub status: EmployeeStatus,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateEmployeeProfileRequest {
    pub organization_id: String,
    pub principal: PrincipalRef,
    pub employee_number: Option<String>,
    pub department_id: Option<String>,
    pub position: Option<String>,
    pub hire_date: Option<DateTime<Utc>>,
    pub metadata: Option<serde_json::Value>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct OnboardEmployeeRequest {
    pub organization_id: String,
    pub employee_id: String,
    pub onboarded_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct OffboardEmployeeRequest {
    pub organization_id: String,
    pub employee_id: String,
    pub offboarded_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecruitmentCandidateStatus {
    Applied,
    Screening,
    Interviewing,
    Offer,
    Hired,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RecruitmentCandidateSummary {
    pub id: String,
    pub organization_id: String,
    pub candidate_name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub role_applied: String,
    pub department_id: Option<String>,
    pub source: Option<String>,
    pub status: RecruitmentCandidateStatus,
    pub owner: PrincipalRef,
    pub resume_asset_id: Option<String>,
    pub notes: Option<String>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateRecruitmentCandidateRequest {
    pub organization_id: String,
    pub candidate_name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub role_applied: String,
    pub department_id: Option<String>,
    pub source: Option<String>,
    pub owner: PrincipalRef,
    pub resume_asset_id: Option<String>,
    pub notes: Option<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateRecruitmentCandidateStageRequest {
    pub organization_id: String,
    pub status: RecruitmentCandidateStatus,
    pub notes: Option<String>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateEmployeeProfileRequest {
    pub organization_id: String,
    pub employee_id: String,
    pub employee_number: Option<String>,
    pub department_id: Option<String>,
    pub position: Option<String>,
    pub hire_date: Option<DateTime<Utc>>,
    pub metadata: Option<serde_json::Value>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EmployeeLifecycleChangeType {
    ProbationReview,
    Regularization,
    Transfer,
    Promotion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EmployeeLifecycleChangeStatus {
    Pending,
    Approved,
    Rejected,
    Completed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EmployeeLifecycleChangeSummary {
    pub id: String,
    pub organization_id: String,
    pub employee_id: String,
    pub change_type: EmployeeLifecycleChangeType,
    pub status: EmployeeLifecycleChangeStatus,
    pub effective_date: chrono::NaiveDate,
    pub from_department_id: Option<String>,
    pub to_department_id: Option<String>,
    pub from_position: Option<String>,
    pub to_position: Option<String>,
    pub reviewer: PrincipalRef,
    pub comment: Option<String>,
    pub created_by: PrincipalRef,
    pub decided_by: Option<PrincipalRef>,
    pub decided_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateEmployeeLifecycleChangeRequest {
    pub organization_id: String,
    pub employee_id: String,
    pub change_type: EmployeeLifecycleChangeType,
    pub effective_date: chrono::NaiveDate,
    pub from_department_id: Option<String>,
    pub to_department_id: Option<String>,
    pub from_position: Option<String>,
    pub to_position: Option<String>,
    pub reviewer: PrincipalRef,
    pub comment: Option<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProcessEmployeeLifecycleChangeRequest {
    pub organization_id: String,
    pub decision: EmployeeLifecycleChangeStatus,
    pub comment: Option<String>,
    pub acted_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EmployeeContractSignatureStatus {
    Unsigned,
    Pending,
    Signed,
    Revoked,
    Expired,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EmployeeContractDocumentSummary {
    pub id: String,
    pub organization_id: String,
    pub employee_id: String,
    pub document_type: String,
    pub document_name: String,
    pub asset_id: Option<String>,
    pub signer: Option<PrincipalRef>,
    pub signature_status: EmployeeContractSignatureStatus,
    pub effective_date: Option<chrono::NaiveDate>,
    pub expiry_date: Option<chrono::NaiveDate>,
    pub metadata: serde_json::Value,
    pub created_by: PrincipalRef,
    pub signed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateEmployeeContractDocumentRequest {
    pub organization_id: String,
    pub employee_id: String,
    pub document_type: String,
    pub document_name: String,
    pub asset_id: Option<String>,
    pub signer: Option<PrincipalRef>,
    pub effective_date: Option<chrono::NaiveDate>,
    pub expiry_date: Option<chrono::NaiveDate>,
    pub metadata: Option<serde_json::Value>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateEmployeeContractSignatureRequest {
    pub organization_id: String,
    pub signature_status: EmployeeContractSignatureStatus,
    pub signer: Option<PrincipalRef>,
    pub metadata: Option<serde_json::Value>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AttendanceStatus {
    Normal,
    Late,
    EarlyLeave,
    Absent,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AttendanceRecordSummary {
    pub id: String,
    pub organization_id: String,
    pub employee_id: String,
    pub date: chrono::NaiveDate,
    pub clock_in: Option<DateTime<Utc>>,
    pub clock_out: Option<DateTime<Utc>>,
    pub status: AttendanceStatus,
    pub remark: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateAttendanceRecordRequest {
    pub organization_id: String,
    pub employee_id: String,
    pub date: chrono::NaiveDate,
    pub clock_in: Option<DateTime<Utc>>,
    pub clock_out: Option<DateTime<Utc>>,
    pub status: Option<AttendanceStatus>,
    pub remark: Option<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AttendanceDeviceSignalType {
    Gps,
    Wifi,
    DeviceFingerprint,
    Face,
    Card,
    VendorSdk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AttendanceDeviceVerificationStatus {
    Verified,
    Warning,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AttendanceDeviceSignalSummary {
    pub signal_type: AttendanceDeviceSignalType,
    pub provider: Option<String>,
    pub value_hash: Option<String>,
    pub matched: bool,
    pub evidence_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AttendanceDeviceEventSummary {
    pub id: String,
    pub organization_id: String,
    pub employee_id: String,
    pub attendance_record_id: String,
    pub vendor: String,
    pub device_id: String,
    pub event_type: String,
    pub occurred_at: DateTime<Utc>,
    pub verification_status: AttendanceDeviceVerificationStatus,
    pub verification_signals: Vec<AttendanceDeviceSignalSummary>,
    pub raw_event_ref: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateAttendanceDeviceEventRequest {
    pub organization_id: String,
    pub employee_id: String,
    pub date: chrono::NaiveDate,
    pub clock_in: Option<DateTime<Utc>>,
    pub clock_out: Option<DateTime<Utc>>,
    pub status: Option<AttendanceStatus>,
    pub remark: Option<String>,
    pub vendor: String,
    pub device_id: String,
    pub event_type: String,
    pub occurred_at: DateTime<Utc>,
    pub verification_signals: Vec<AttendanceDeviceSignalSummary>,
    pub raw_event_ref: Option<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AttendanceDeviceEventResponse {
    pub event: AttendanceDeviceEventSummary,
    pub attendance_record: AttendanceRecordSummary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AttendanceAdjustmentStatus {
    Pending,
    Approved,
    Rejected,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AttendanceAdjustmentRequestSummary {
    pub id: String,
    pub organization_id: String,
    pub employee_id: String,
    pub date: chrono::NaiveDate,
    pub requested_clock_in: Option<DateTime<Utc>>,
    pub requested_clock_out: Option<DateTime<Utc>>,
    pub requested_status: AttendanceStatus,
    pub reason: Option<String>,
    pub status: AttendanceAdjustmentStatus,
    pub approver: PrincipalRef,
    pub approved_by: Option<PrincipalRef>,
    pub decision_comment: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateAttendanceAdjustmentRequestRequest {
    pub organization_id: String,
    pub employee_id: String,
    pub date: chrono::NaiveDate,
    pub requested_clock_in: Option<DateTime<Utc>>,
    pub requested_clock_out: Option<DateTime<Utc>>,
    pub requested_status: Option<AttendanceStatus>,
    pub reason: Option<String>,
    pub approver: PrincipalRef,
    pub requested_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProcessAttendanceAdjustmentRequestRequest {
    pub decision: AttendanceAdjustmentStatus,
    pub comment: Option<String>,
    pub acted_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LeaveRequestStatus {
    Pending,
    Approved,
    Rejected,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LeaveType {
    Annual,
    Sick,
    Personal,
    Maternity,
    Paternity,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LeaveRequestSummary {
    pub id: String,
    pub organization_id: String,
    pub applicant: PrincipalRef,
    pub leave_type: LeaveType,
    pub start_date: chrono::NaiveDate,
    pub end_date: chrono::NaiveDate,
    pub reason: Option<String>,
    pub status: LeaveRequestStatus,
    pub approver: Option<PrincipalRef>,
    pub decision_comment: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateLeaveRequestRequest {
    pub organization_id: String,
    pub leave_type: LeaveType,
    pub start_date: chrono::NaiveDate,
    pub end_date: chrono::NaiveDate,
    pub reason: Option<String>,
    pub approver: PrincipalRef,
    pub applied_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProcessLeaveRequestRequest {
    pub decision: LeaveRequestStatus,
    pub comment: Option<String>,
    pub acted_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    Active,
    OnHold,
    Completed,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProjectSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub description: Option<String>,
    pub status: ProjectStatus,
    pub owner: PrincipalRef,
    pub space_id: Option<String>,
    pub start_date: Option<chrono::NaiveDate>,
    pub end_date: Option<chrono::NaiveDate>,
    pub progress: f64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateProjectRequest {
    pub organization_id: String,
    pub name: String,
    pub description: Option<String>,
    pub owner: PrincipalRef,
    pub space_id: Option<String>,
    pub start_date: Option<chrono::NaiveDate>,
    pub end_date: Option<chrono::NaiveDate>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateProjectRequest {
    pub organization_id: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub status: Option<ProjectStatus>,
    pub owner: Option<PrincipalRef>,
    pub space_id: Option<String>,
    pub start_date: Option<chrono::NaiveDate>,
    pub end_date: Option<chrono::NaiveDate>,
    pub progress: Option<f64>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ArchiveProjectRequest {
    pub organization_id: String,
    pub archived_by: PrincipalRef,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Pending,
    InProgress,
    Completed,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskPriority {
    P0,
    P1,
    P2,
    P3,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct TaskSummary {
    pub id: String,
    pub organization_id: String,
    pub title: String,
    pub status: TaskStatus,
    pub priority: TaskPriority,
    pub assignee: Option<PrincipalRef>,
    pub calendar_event_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateTaskRequest {
    pub organization_id: String,
    pub title: String,
    pub priority: Option<TaskPriority>,
    pub assignee: Option<PrincipalRef>,
    pub calendar_event_id: Option<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DashboardSummary {
    pub organizations: usize,
    pub fleets: usize,
    pub tasks: usize,
    pub organization_members: usize,
    pub fleet_agents: usize,
    pub audit_logs: usize,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkbenchTaskBuckets {
    pub blocked_count: usize,
    pub in_progress_count: usize,
    pub pending_count: usize,
    pub blocked_items: Vec<TaskSummary>,
    pub in_progress_items: Vec<TaskSummary>,
    pub pending_items: Vec<TaskSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkbenchRuntimeSummary {
    pub online_agents: usize,
    pub busy_agents: usize,
    pub offline_agents: usize,
    pub pending_commands: usize,
    pub failed_commands: usize,
    pub recent_agents: Vec<RuntimeAgentSummary>,
    pub recent_commands: Vec<FleetCommandSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeConsoleOrganization {
    pub id: String,
    pub actor: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeConsoleCapabilities {
    pub visibility_scope: String,
    pub can_view_runtime_hub: bool,
    pub can_view_global_audit: bool,
    pub can_issue_fleet_command: bool,
    pub can_view_evidence: bool,
    pub can_manage_fleet: bool,
    pub can_approve: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeConsoleResponse {
    pub status: String,
    pub organization: RuntimeConsoleOrganization,
    pub actor_role: OrganizationMemberRole,
    pub capabilities: RuntimeConsoleCapabilities,
    pub runtime_hub: WorkbenchRuntimeSummary,
    pub agents: Vec<RuntimeAgentSummary>,
    pub commands: Vec<FleetCommandSummary>,
    pub receipts: Vec<RuntimeCommandReceiptReadSummary>,
    pub audit_feed: Vec<WorkbenchFeedEntry>,
    pub focus_actions: Vec<WorkbenchFocusAction>,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkbenchKnowledgeSummary {
    pub spaces: usize,
    pub published_documents: usize,
    pub published_articles: usize,
    pub recent_documents: Vec<DocumentSummary>,
    pub recent_articles: Vec<KnowledgeArticleSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkbenchDomainSummary {
    pub key: String,
    pub label: String,
    pub backend_owner: String,
    pub status: String,
    pub entrypoint: String,
    pub api_path: String,
    pub required_permission: String,
    pub visible_count: usize,
    pub pending_count: usize,
    pub blocked_count: usize,
    pub primary_action: String,
    pub disabled_reason: Option<String>,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkbenchFocusAction {
    pub kind: String,
    pub resource_id: String,
    pub title: String,
    pub reason: String,
    pub priority: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkbenchAvailabilityStatus {
    Available,
    Busy,
    Blocked,
    OnLeave,
    Inactive,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkbenchTeamMemberScheduleSummary {
    pub principal: PrincipalRef,
    pub role: OrganizationMemberRole,
    pub department_id: Option<String>,
    pub position: Option<String>,
    pub employee_status: Option<EmployeeStatus>,
    pub availability_status: WorkbenchAvailabilityStatus,
    pub busy_slot_count: usize,
    pub task_count: usize,
    pub blocked_task_count: usize,
    pub next_busy_slot: Option<CalendarBusySlotSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkbenchDepartmentScheduleSummary {
    pub department: DepartmentSummary,
    pub member_count: usize,
    pub available_member_count: usize,
    pub busy_member_count: usize,
    pub blocked_task_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkbenchTeamScheduleResponse {
    pub organization_id: String,
    pub range_start: DateTime<Utc>,
    pub range_end: DateTime<Utc>,
    pub department_id: Option<String>,
    pub total_members: usize,
    pub available_members: usize,
    pub busy_members: usize,
    pub on_leave_members: usize,
    pub blocked_task_members: usize,
    pub members: Vec<WorkbenchTeamMemberScheduleSummary>,
    pub departments: Vec<WorkbenchDepartmentScheduleSummary>,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkbenchMetricSummary {
    pub key: String,
    pub label: String,
    pub value: i64,
    pub unit: String,
    pub status: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkbenchMetricGroupSummary {
    pub key: String,
    pub label: String,
    pub metrics: Vec<WorkbenchMetricSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkbenchMetricsResponse {
    pub organization_id: String,
    pub range_start: DateTime<Utc>,
    pub range_end: DateTime<Utc>,
    pub groups: Vec<WorkbenchMetricGroupSummary>,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkbenchCardVisibility {
    Private,
    Organization,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkbenchCardStatus {
    Active,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkbenchCustomCardSummary {
    pub id: String,
    pub organization_id: String,
    pub title: String,
    pub card_type: String,
    pub position: i32,
    pub config: serde_json::Value,
    pub visibility: WorkbenchCardVisibility,
    pub status: WorkbenchCardStatus,
    pub owner: Option<PrincipalRef>,
    pub created_by: PrincipalRef,
    pub updated_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateWorkbenchCustomCardRequest {
    pub organization_id: String,
    pub title: String,
    pub card_type: String,
    pub position: Option<i32>,
    pub config: serde_json::Value,
    pub visibility: WorkbenchCardVisibility,
    pub owner: Option<PrincipalRef>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateWorkbenchCustomCardRequest {
    pub organization_id: String,
    pub title: Option<String>,
    pub card_type: Option<String>,
    pub position: Option<i32>,
    pub config: Option<serde_json::Value>,
    pub visibility: Option<WorkbenchCardVisibility>,
    pub owner: Option<PrincipalRef>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ArchiveWorkbenchCustomCardRequest {
    pub organization_id: String,
    pub archived_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkbenchResponse {
    pub organization_id: String,
    pub actor: PrincipalRef,
    pub open_todos: Vec<TodoSummary>,
    pub actionable_approvals: Vec<ApprovalSummary>,
    pub task_workbench: WorkbenchTaskBuckets,
    pub runtime_workbench: WorkbenchRuntimeSummary,
    pub knowledge_workbench: WorkbenchKnowledgeSummary,
    #[serde(default)]
    pub domain_summaries: Vec<WorkbenchDomainSummary>,
    pub custom_cards: Vec<WorkbenchCustomCardSummary>,
    pub team_schedule: WorkbenchTeamScheduleResponse,
    pub metrics: WorkbenchMetricsResponse,
    pub focus_actions: Vec<WorkbenchFocusAction>,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkbenchFeedEntry {
    pub id: String,
    pub action: AuditAction,
    pub resource_type: AuditResource,
    pub resource_id: String,
    pub title: String,
    pub occurred_at: DateTime<Utc>,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkbenchFeedResponse {
    pub organization_id: String,
    pub items: Vec<WorkbenchFeedEntry>,
    pub limit: usize,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuditAction {
    OrganizationCreated,
    OrganizationSuspended,
    OrganizationDeleted,
    OrganizationReactivated,
    OrganizationPolicyUpdated,
    OrganizationCertificationSubmitted,
    OrganizationCertificationMaterialAdded,
    OrganizationCertificationReviewed,
    OrganizationMemberAdded,
    FleetCreated,
    FleetAgentAdded,
    RuntimeAgentRegistered,
    RuntimeAgentHeartbeatRecorded,
    FleetCommandIssued,
    FleetCommandDelivered,
    FleetCommandCompleted,
    FleetCommandFailed,
    SpaceCreated,
    DocumentCreated,
    DocumentCommentAdded,
    DocumentCommentResolved,
    DocumentAclEntryUpserted,
    DocumentTemplateCreated,
    DocumentCreatedFromTemplate,
    DocumentCollaborationSessionStarted,
    DocumentCollaborationSessionClosed,
    KnowledgeArticlePublished,
    KnowledgeSearchPerformed,
    KnowledgeReferenceCreated,
    KnowledgeFavoriteUpdated,
    KnowledgeRecentVisitRecorded,
    KnowledgeQuestionAnswered,
    EnterpriseAssetFolderCreated,
    EnterpriseAssetCreated,
    EnterpriseAssetUpdated,
    EnterpriseAssetArchived,
    EnterpriseAssetRestored,
    EnterpriseAssetStorageGrantIssued,
    EnterpriseAssetVersionCreated,
    EnterpriseAssetPreviewRequested,
    TaskCreated,
    ApprovalTemplateCreated,
    ApprovalTemplateUpdated,
    ApprovalTemplateArchived,
    ApprovalTemplateRestored,
    ApprovalSubmitted,
    ApprovalAdvanced,
    ApprovalApproved,
    ApprovalRejected,
    ApprovalWithdrawn,
    ApprovalTransferred,
    ApprovalSignAdded,
    ApprovalCommentAdded,
    ApprovalEvidenceAttached,
    TodoGenerated,
    TodoCompleted,
    TodoCancelled,
    NotificationPreferenceUpdated,
    AppPermissionGranted,
    AppPermissionRevoked,
    AgentCredentialProvisioned,
    AgentCredentialRotated,
    AgentCredentialRevoked,
    ControlledSecretCreated,
    ControlledSecretRotated,
    ControlledSecretRevoked,
    ControlledSecretGranted,
    ControlledSecretMaterialized,
    DepartmentCreated,
    DepartmentMoved,
    JobPositionCreated,
    ReportingLineSet,
    OrganizationMembersImported,
    OrganizationMembersExported,
    CalendarEventCreated,
    CalendarEventUpdated,
    CalendarFreeBusyQueried,
    CalendarEventDeleted,
    MeetingCreated,
    MeetingCheckedIn,
    MeetingAdmissionRequested,
    MeetingAdmissionResolved,
    MeetingCollaborationStarted,
    MeetingCollaborationCompleted,
    MeetingMinutesPublished,
    MeetingRoomCreated,
    MeetingRoomUpdated,
    MeetingRoomBooked,
    AnnouncementPublished,
    AnnouncementReadConfirmed,
    ReportTemplateCreated,
    ReportSubmitted,
    BiDashboardCreated,
    BiMetricDefinitionCreated,
    BiQueryExecutionRequested,
    BiQueryExecutionCompleted,
    BiExportRequested,
    BiAnalyticsReportViewed,
    EmployeeProfileCreated,
    EmployeeProfileUpdated,
    EmployeeOnboarded,
    EmployeeOffboarded,
    RecruitmentCandidateCreated,
    RecruitmentCandidateStageUpdated,
    EmployeeLifecycleChangeCreated,
    EmployeeLifecycleChangeProcessed,
    EmployeeContractDocumentBound,
    EmployeeContractSignatureUpdated,
    AttendanceDeviceEventRecorded,
    AttendanceRecordCreated,
    AttendanceRecordUpdated,
    AttendanceAdjustmentRequested,
    AttendanceAdjustmentApproved,
    AttendanceAdjustmentRejected,
    AttendanceExceptionsExported,
    LeaveRequestCreated,
    LeaveRequestApproved,
    LeaveRequestRejected,
    ProjectCreated,
    ProjectUpdated,
    ProjectArchived,
    SsoCallbackProcessed,
    RoleCreated,
    RoleMenuBound,
    RoleAssigned,
    DataScopeUpdated,
    ExternalContactCreated,
    ExternalCollaborationSpaceCreated,
    ExternalCollaborationSpaceArchived,
    ExternalCollaborationSpacePortalViewed,
    EmailAccountCreated,
    EmailMessageArchived,
    EmailMessageConvertedToTask,
    EmailDraftCreated,
    EmailDraftSubmitted,
    EmailDraftReviewed,
    EmailDraftSendQueued,
    FinanceBudgetCreated,
    ExpenseClaimSubmitted,
    ExpenseClaimApproved,
    ExpenseClaimRejected,
    ExpenseClaimPaid,
    ProcurementRequestSubmitted,
    ProcurementRequestApproved,
    ProcurementRequestRejected,
    PasswordResetRequested,
    PasswordResetCompleted,
    PhoneLoginCodeRequested,
    PhoneLoginCompleted,
    AuthLoginRecorded,
    DeviceBound,
    DeviceTrustUpdated,
    SessionForceLogout,
    RiskAlertTriggered,
    RiskAlertResolved,
    ConversationCreated,
    ConversationUpdated,
    MessageSent,
    MessageRecalled,
    BotCreated,
    BotInstalled,
    BotUninstalled,
    CardTemplateCreated,
    CardSent,
    CardCallbackProcessed,
    DocumentVersionCreated,
    DocumentVersionRestored,
    ShareLinkCreated,
    ShareLinkRevoked,
    GlobalSearchPerformed,
    AnnouncementExported,
    FormTemplateCreated,
    FormFieldLibraryItemCreated,
    FormFillLinkCreated,
    FormFillLinkSubmitted,
    FormSubmissionSubmitted,
    FormSubmissionsExported,
    ApprovalReminded,
    ApprovalArchived,
    TripRequestCreated,
    TripRequestApproved,
    TripRequestRejected,
    OvertimeRequestCreated,
    OvertimeRequestApproved,
    OvertimeRequestRejected,
    AttendanceGroupCreated,
    ShiftTemplateCreated,
    EmployeeDocumentBound,
    AssetAllocated,
    AssetReturned,
    VisitorRegistered,
    WorkItemCreated,
    WorkItemUpdated,
    MilestoneCreated,
    OkrObjectiveCreated,
    PerformanceKpiCreated,
    PerformanceReviewCreated,
    PerformanceReviewCompleted,
    PerformanceOneOnOneCreated,
    PerformanceOneOnOneCompleted,
    PerformanceBonusCoefficientSet,
    PerformanceManagerReportViewed,
    RiskCreated,
    RiskResolved,
    RetroCreated,
    WebhookCreated,
    WebhookUpdated,
    WebhookDeliveryQueued,
    WebhookDeliveryDelivered,
    WebhookDeliveryFailed,
    QuotaSet,
    QuotaUsageRecorded,
    QuotaUsageDenied,
    EventSubscriptionCreated,
    LowCodePageCreated,
    LowCodePageVersionPublished,
    LowCodeDataModelCreated,
    LowCodeAutomationRuleCreated,
    LowCodeAutomationRuleStatusUpdated,
    LowCodeAutomationRunQueued,
    LowCodeAutomationRunCompleted,
    AppPublishedToMarket,
    AppMarketEntryReviewed,
    AppMarketEntryInstalled,
    AppMarketEntryUninstalled,
    ExportApprovalRequested,
    ExportApprovalProcessed,
    AuditLogExported,
    BackupCreated,
    BackupRestored,
    ReleaseGovernanceCreated,
    ReleaseGovernanceUpdated,
    AdminSubaccountCreated,
    AdminSubaccountStatusUpdated,
    AdminSubaccountPasswordReset,
    AdminDelegated,
    AdminDelegateRevoked,
    FieldMaskingRuleCreated,
    CrossProductReceiptRecorded,
    LicenseActivated,
    LicenseActivationDenied,
    LicenseRevoked,
    PrincipalAuthorizeEvaluated,
    DeploymentInstanceHeartbeatRecorded,
    DeploymentRehearsalRecorded,
    WorkbenchCardCreated,
    WorkbenchCardUpdated,
    WorkbenchCardArchived,
    WorkbenchTeamScheduleViewed,
    WorkbenchMetricsViewed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuditSeverity {
    Info,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuditResource {
    Organization,
    OrganizationPolicy,
    OrganizationCertification,
    OrganizationCertificationMaterial,
    OrganizationMember,
    Fleet,
    FleetAgent,
    RuntimeAgent,
    FleetCommand,
    FleetCommandReceipt,
    Space,
    Document,
    KnowledgeArticle,
    KnowledgeSearch,
    KnowledgeReference,
    KnowledgeFavorite,
    KnowledgeRecentVisit,
    EnterpriseAssetFolder,
    EnterpriseAsset,
    EnterpriseAssetStorageGrant,
    EnterpriseAssetVersion,
    EnterpriseAssetPreviewJob,
    Task,
    ApprovalTemplate,
    Approval,
    ApprovalComment,
    ApprovalEvidence,
    Todo,
    NotificationPreference,
    AppPermissionGrant,
    AgentCredential,
    ControlledSecret,
    ControlledSecretGrant,
    Department,
    JobPosition,
    ReportingLine,
    OrganizationMemberImport,
    OrganizationMemberExport,
    CalendarEvent,
    CalendarFreeBusy,
    Meeting,
    MeetingRoom,
    MeetingRoomBooking,
    Announcement,
    AnnouncementRead,
    ReportTemplate,
    Report,
    BiDashboard,
    BiMetricDefinition,
    BiQueryExecution,
    BiExportRequest,
    BiAnalyticsReport,
    EmployeeProfile,
    RecruitmentCandidate,
    EmployeeLifecycleChange,
    EmployeeContractDocument,
    AttendanceRecord,
    AttendanceAdjustmentRequest,
    LeaveRequest,
    Project,
    SsoSession,
    Role,
    DataScope,
    ExternalContact,
    ExternalCollaborationSpace,
    EmailAccount,
    EmailMessage,
    EmailDraft,
    FinanceBudget,
    ExpenseClaim,
    ProcurementRequest,
    PasswordReset,
    PhoneLogin,
    AuthEvent,
    Device,
    Session,
    RiskAlert,
    Conversation,
    Message,
    Bot,
    CardTemplate,
    CardInstance,
    DocumentComment,
    DocumentAclEntry,
    DocumentTemplate,
    DocumentCollaborationSession,
    DocumentVersion,
    ShareLink,
    FormTemplate,
    FormFieldLibraryItem,
    FormFillLink,
    FormSubmission,
    TripRequest,
    OvertimeRequest,
    AttendanceDeviceEvent,
    AttendanceGroup,
    ShiftTemplate,
    EmployeeDocument,
    Asset,
    Visitor,
    WorkItem,
    Milestone,
    OkrObjective,
    PerformanceKpi,
    PerformanceReview,
    PerformanceOneOnOne,
    PerformanceBonusCoefficient,
    PerformanceManagerReport,
    Risk,
    Retro,
    Webhook,
    WebhookDelivery,
    Quota,
    QuotaUsage,
    EventSubscription,
    LowCodePage,
    LowCodePageVersion,
    LowCodeDataModel,
    LowCodeAutomationRule,
    LowCodeAutomationRun,
    AppMarketEntry,
    AppMarketInstall,
    ExportApproval,
    AuditExport,
    Backup,
    ReleaseGovernance,
    AdminDelegate,
    FieldMaskingRule,
    CrossProductReceipt,
    LicenseActivation,
    DeploymentInstance,
    PrincipalAuthorizeDecision,
    WorkbenchCard,
    WorkbenchTeamSchedule,
    WorkbenchMetrics,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AuditLogEntry {
    pub id: String,
    pub action: AuditAction,
    pub severity: AuditSeverity,
    pub actor: AuditActor,
    pub resource_type: AuditResource,
    pub resource_id: String,
    pub organization_id: Option<String>,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuditResult {
    Success,
    Denied,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AuditEvent {
    pub id: String,
    pub actor: AuditActor,
    pub action: String,
    pub resource: ResourceRef,
    pub result: AuditResult,
    pub reason: Option<String>,
    pub request_id: Option<String>,
    pub trace_id: Option<String>,
    pub organization_id: Option<String>,
    pub occurred_at: DateTime<Utc>,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AuditCount {
    pub key: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AuditLogStats {
    pub total: usize,
    pub by_action: Vec<AuditCount>,
    pub by_resource: Vec<AuditCount>,
    pub by_severity: Vec<AuditCount>,
    pub by_principal_type: Vec<AuditCount>,
    pub recent_critical: Vec<AuditLogEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ComplianceControlState {
    Pass,
    Attention,
    Missing,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ComplianceControlSummary {
    pub key: String,
    pub state: ComplianceControlState,
    pub evidence_count: usize,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ComplianceRiskAlertSummary {
    pub total: usize,
    pub unresolved: usize,
    pub high_or_critical: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ComplianceExportApprovalSummary {
    pub total: usize,
    pub pending: usize,
    pub approved: usize,
    pub rejected: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ComplianceReportSummary {
    pub organization_id: String,
    pub generated_at: DateTime<Utc>,
    pub audit: AuditLogStats,
    pub risk_alerts: ComplianceRiskAlertSummary,
    pub export_approvals: ComplianceExportApprovalSummary,
    pub field_masking_rule_count: usize,
    pub controls: Vec<ComplianceControlSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AuditExportRequest {
    pub organization_id: String,
    pub format: String,
    pub requested_by: PrincipalRef,
    pub action: Option<AuditAction>,
    pub resource_type: Option<AuditResource>,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AuditExportResult {
    pub id: String,
    pub organization_id: String,
    pub format: String,
    pub record_count: usize,
    pub checksum: String,
    pub content: String,
    pub exported_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PermissionDenialSummary {
    pub id: String,
    pub organization_id: Option<String>,
    pub action: String,
    pub actor: AuditActor,
    pub resource_type: String,
    pub resource_id: String,
    pub deny_reason: String,
    pub code: String,
    pub message: String,
    pub created_at: DateTime<Utc>,
}

pub fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", Uuid::new_v4())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn principal_validation_rejects_blank_ids() {
        let principal = PrincipalRef::new("  ", PrincipalType::Human);

        assert_eq!(
            principal.validate(),
            Err(PrincipalValidationError::EmptyPrincipalId)
        );
    }

    #[test]
    fn principal_type_covers_unified_actor_set() {
        assert_eq!(PrincipalType::Human.as_str(), "human");
        assert_eq!(PrincipalType::Agent.as_str(), "agent");
        assert_eq!(PrincipalType::App.as_str(), "app");
        assert_eq!(PrincipalType::Bot.as_str(), "bot");
        assert!(PrincipalType::System.is_legacy_system());
    }

    #[test]
    fn principal_type_organization_as_str() {
        assert_eq!(PrincipalType::Organization.as_str(), "organization");
        assert!(!PrincipalType::Organization.is_legacy_system());
        // serde snake_case 值 = "organization"
        let j = serde_json::to_string(&PrincipalType::Organization).unwrap();
        assert_eq!(j, "\"organization\"");
    }

    #[test]
    fn api_error_denial_preserves_stable_reason() {
        let error = ApiError::denial(
            error_codes::TENANT_SCOPE_MISMATCH,
            "tenant mismatch",
            error_codes::TENANT_SCOPE_MISMATCH,
        )
        .with_request_id(Some("req-1".to_string()));

        assert_eq!(error.code, error_codes::TENANT_SCOPE_MISMATCH);
        assert_eq!(
            error.deny_reason.as_deref(),
            Some(error_codes::TENANT_SCOPE_MISMATCH)
        );
        assert_eq!(error.request_id.as_deref(), Some("req-1"));
    }

    #[test]
    fn api_envelope_preserves_success_and_denial_shape() {
        let success =
            ApiEnvelope::success(serde_json::json!({"id": "ok-1"}), Some("req-1".to_string()));
        assert!(success.success);
        assert_eq!(success.code, "ok");
        assert_eq!(success.request_id.as_deref(), Some("req-1"));
        assert_eq!(success.data, Some(serde_json::json!({"id": "ok-1"})));

        let failure: ApiEnvelope<serde_json::Value> = ApiEnvelope::failure(
            ApiError::denial(
                error_codes::INSUFFICIENT_ROLE,
                "role denied",
                error_codes::INSUFFICIENT_ROLE,
            )
            .with_request_id(Some("req-2".to_string())),
        );
        assert!(!failure.success);
        assert_eq!(failure.code, error_codes::INSUFFICIENT_ROLE);
        assert_eq!(
            failure.deny_reason.as_deref(),
            Some(error_codes::INSUFFICIENT_ROLE)
        );
        assert_eq!(failure.request_id.as_deref(), Some("req-2"));
        assert_eq!(failure.data, None);
    }

    #[test]
    fn event_envelope_carries_cross_product_routing_metadata() {
        let event = EventEnvelope::new(
            "enterprise_os.license.activated",
            PrincipalRef::new("app-1", PrincipalType::App),
            ResourceRef::new("license", "lic-1"),
            "idem-1",
            "2026-05-01",
            serde_json::json!({"status": "active"}),
        )
        .with_tenant_id("org-1")
        .with_request_id(Some("req-1".to_string()))
        .with_trace_id(Some("trace-1".to_string()));

        assert!(event.event_id.starts_with("evt_"));
        assert_eq!(event.topic, "enterprise_os.license.activated");
        assert_eq!(event.tenant_id.as_deref(), Some("org-1"));
        assert_eq!(event.subject.principal_type, PrincipalType::App);
        assert_eq!(event.resource.resource_type, "license");
        assert_eq!(event.resource.resource_id, "lic-1");
        assert_eq!(event.idempotency_key, "idem-1");
        assert_eq!(event.request_id.as_deref(), Some("req-1"));
        assert_eq!(event.trace_id.as_deref(), Some("trace-1"));
        assert_eq!(event.schema_version, "2026-05-01");
    }

    #[test]
    fn deployment_event_and_capability_ids_preserve_dotted_contract_values() {
        assert_eq!(
            serde_json::to_value(DeploymentEventKind::DeploymentPlanCreated).unwrap(),
            serde_json::json!("deployment.plan.created")
        );
        assert_eq!(
            serde_json::to_value(DeploymentCapabilityId::FleetDeploymentInstall).unwrap(),
            serde_json::json!("fleet.deployment.install")
        );
        assert_eq!(
            serde_json::to_value(NodeRole::ControlPlane).unwrap(),
            serde_json::json!("control-plane")
        );
        assert_eq!(
            serde_json::to_value(DeploymentPlanStatus::WaitingForNode).unwrap(),
            serde_json::json!("waiting_for_node")
        );
        assert_eq!(
            serde_json::to_value(DeploymentPlanStatus::Installing).unwrap(),
            serde_json::json!("installing")
        );
        assert_eq!(
            serde_json::to_value(DeploymentPlanStatus::Timeout).unwrap(),
            serde_json::json!("timeout")
        );
        assert_eq!(
            serde_json::to_value(DeploymentPhaseStatus::Dispatched).unwrap(),
            serde_json::json!("dispatched")
        );
    }

    #[test]
    fn action_result_preserves_dispatch_and_disabled_reason_shape() {
        let success = ActionResult::success(
            "enterprise_os.mail.send",
            ResourceRef::new("email_draft", "draft-1"),
            PrincipalRef::new("user-1", PrincipalType::Human),
        )
        .with_receipt_id("receipt-1")
        .with_metadata(serde_json::json!({"provider": "smtp"}));

        assert_eq!(success.status, ActionResultStatus::Succeeded);
        assert_eq!(success.action, "enterprise_os.mail.send");
        assert_eq!(success.resource.resource_type, "email_draft");
        assert_eq!(success.receipt_id.as_deref(), Some("receipt-1"));
        assert_eq!(success.metadata["provider"], "smtp");

        let blocked = ActionResult::disabled(
            "enterprise_os.meeting.join",
            ResourceRef::new("meeting", "meeting-1"),
            PrincipalRef::new("user-1", PrincipalType::Human),
            DisabledReason::ProviderBlocked,
            "meeting provider credential is not configured",
        );

        assert_eq!(blocked.status, ActionResultStatus::Disabled);
        let disabled_reason = blocked
            .disabled_reason
            .as_ref()
            .expect("disabled action should carry reason");
        assert_eq!(disabled_reason.reason, DisabledReason::ProviderBlocked);
        assert_eq!(
            disabled_reason.message,
            "meeting provider credential is not configured"
        );
    }

    #[test]
    fn cross_product_receipt_covers_required_backend_closure_statuses() {
        let receipt = CrossProductReceipt::failed(
            "enterprise_os.mail.sync",
            "org-1",
            ResourceRef::new("email_account", "acct-1"),
            PrincipalRef::new("agent-1", PrincipalType::Agent),
            ApiError::new("provider_timeout", "mail provider sync timed out"),
        )
        .with_inbox_message_id("inbox-1")
        .with_outbox_event_id("outbox-1");

        assert!(receipt.receipt_id.starts_with("receipt_"));
        assert_eq!(receipt.status, CrossProductReceiptStatus::Failed);
        assert_eq!(receipt.organization_id, "org-1");
        assert_eq!(receipt.resource.resource_type, "email_account");
        assert_eq!(receipt.inbox_message_id.as_deref(), Some("inbox-1"));
        assert_eq!(receipt.outbox_event_id.as_deref(), Some("outbox-1"));
        assert_eq!(
            receipt.error.as_ref().map(|error| error.code.as_str()),
            Some("provider_timeout")
        );

        let approval = CrossProductReceipt::approval_required(
            "enterprise_os.app_center.install",
            "org-1",
            ResourceRef::new("app_market_entry", "app-1"),
            PrincipalRef::new("user-1", PrincipalType::Human),
        );
        assert_eq!(approval.status, CrossProductReceiptStatus::ApprovalRequired);
    }

    #[test]
    fn audit_actor_normalizes_empty_source() {
        let actor = AuditActor::new(PrincipalRef::new("agent-1", PrincipalType::Agent), " ");

        assert_eq!(actor.source, DEFAULT_AUDIT_SOURCE);
    }
}

// ── T2: Identity & Security Governance ──

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SsoCallbackRequest {
    pub organization_id: String,
    pub provider: String,
    pub code: String,
    pub state: Option<String>,
    pub redirect_uri: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SsoSessionResponse {
    pub session_id: String,
    pub principal: PrincipalRef,
    pub organization_id: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RoleScope {
    Global,
    Organization,
    Department,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RoleSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub description: Option<String>,
    pub scope: RoleScope,
    pub menu_permissions: Vec<String>,
    pub data_scope: Option<DataScope>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateRoleRequest {
    pub organization_id: String,
    pub name: String,
    pub description: Option<String>,
    pub scope: RoleScope,
    pub menu_permissions: Vec<String>,
    pub data_scope: Option<DataScope>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DataScope {
    pub scope_type: DataScopeType,
    pub department_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DataScopeType {
    All,
    DepartmentAndSub,
    DepartmentOnly,
    SelfOnly,
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BindRoleMenuRequest {
    pub organization_id: String,
    pub role_id: String,
    pub menu_permissions: Vec<String>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExternalContactSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub company: Option<String>,
    pub position: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub tags: Vec<String>,
    pub owner: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateExternalContactRequest {
    pub organization_id: String,
    pub name: String,
    pub company: Option<String>,
    pub position: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub tags: Vec<String>,
    pub owner: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExternalCollaborationSpaceKind {
    Customer,
    Supplier,
    Partner,
    Project,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExternalCollaborationSpaceStatus {
    Active,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExternalCollaborationMemberSummary {
    pub external_contact: ExternalContactSummary,
    pub role: String,
    pub added_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExternalCollaborationSpaceSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub space_kind: ExternalCollaborationSpaceKind,
    pub status: ExternalCollaborationSpaceStatus,
    pub owner: PrincipalRef,
    pub linked_project_id: Option<String>,
    pub conversation_id: Option<String>,
    pub share_link_id: Option<String>,
    pub external_contacts: Vec<ExternalCollaborationMemberSummary>,
    pub metadata: serde_json::Value,
    pub created_by: PrincipalRef,
    pub archived_by: Option<PrincipalRef>,
    pub archive_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub archived_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PublicExternalCollaborationContactSummary {
    pub name: String,
    pub company: Option<String>,
    pub position: Option<String>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PublicExternalCollaborationSpaceSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub space_kind: ExternalCollaborationSpaceKind,
    pub status: ExternalCollaborationSpaceStatus,
    pub linked_project_id: Option<String>,
    pub external_contacts: Vec<PublicExternalCollaborationContactSummary>,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PublicExternalCollaborationPortalSummary {
    pub token: String,
    pub status: ShareLinkStatus,
    pub expires_at: Option<DateTime<Utc>>,
    pub allow_download: bool,
    pub space: PublicExternalCollaborationSpaceSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExchangeExternalCollaborationPortalRequest {
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateExternalCollaborationSpaceRequest {
    pub organization_id: String,
    pub name: String,
    pub space_kind: ExternalCollaborationSpaceKind,
    pub owner: PrincipalRef,
    pub external_contact_ids: Vec<String>,
    pub linked_project_id: Option<String>,
    pub conversation_id: Option<String>,
    pub share_link_id: Option<String>,
    pub metadata: Option<serde_json::Value>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ArchiveExternalCollaborationSpaceRequest {
    pub organization_id: String,
    pub archived_by: PrincipalRef,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EmailAccountStatus {
    Active,
    Disabled,
    Disconnected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EmailSendPolicy {
    DraftOnly,
    ApprovalRequired,
    AuthorizedSend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EmailMessageDirection {
    Inbound,
    Outbound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EmailDraftStatus {
    Draft,
    PendingApproval,
    Approved,
    Rejected,
    SendQueued,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EmailDraftReviewDecision {
    Approve,
    Reject,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EmailAccountSummary {
    pub id: String,
    pub organization_id: String,
    pub address: String,
    pub provider: String,
    pub display_name: Option<String>,
    pub owner: PrincipalRef,
    pub status: EmailAccountStatus,
    pub send_policy: EmailSendPolicy,
    pub archive_enabled: bool,
    pub last_sync_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateEmailAccountRequest {
    pub organization_id: String,
    pub address: String,
    pub provider: String,
    pub display_name: Option<String>,
    pub owner: PrincipalRef,
    pub send_policy: Option<EmailSendPolicy>,
    pub archive_enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EmailMessageSummary {
    pub id: String,
    pub organization_id: String,
    pub account_id: String,
    pub direction: EmailMessageDirection,
    pub from_address: String,
    pub to_addresses: Vec<String>,
    pub cc_addresses: Vec<String>,
    pub subject: String,
    pub body_preview: Option<String>,
    pub external_contact_id: Option<String>,
    pub archived_by: PrincipalRef,
    pub message_timestamp: DateTime<Utc>,
    pub linked_task_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ArchiveEmailMessageRequest {
    pub organization_id: String,
    pub account_id: String,
    pub direction: EmailMessageDirection,
    pub from_address: String,
    pub to_addresses: Vec<String>,
    pub cc_addresses: Vec<String>,
    pub subject: String,
    pub body_preview: Option<String>,
    pub external_contact_id: Option<String>,
    pub archived_by: PrincipalRef,
    pub message_timestamp: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ConvertEmailMessageToTaskRequest {
    pub organization_id: String,
    pub assignee: Option<PrincipalRef>,
    pub priority: Option<TaskPriority>,
    pub converted_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EmailMessageTaskConversionResult {
    pub message: EmailMessageSummary,
    pub task: TaskSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EmailDraftSummary {
    pub id: String,
    pub organization_id: String,
    pub account_id: String,
    pub to_addresses: Vec<String>,
    pub cc_addresses: Vec<String>,
    pub subject: String,
    pub body: String,
    pub status: EmailDraftStatus,
    pub send_policy: EmailSendPolicy,
    pub created_by: PrincipalRef,
    pub approver: Option<PrincipalRef>,
    pub rejection_reason: Option<String>,
    pub submitted_at: Option<DateTime<Utc>>,
    pub approved_at: Option<DateTime<Utc>>,
    pub sent_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateEmailDraftRequest {
    pub organization_id: String,
    pub account_id: String,
    pub to_addresses: Vec<String>,
    pub cc_addresses: Vec<String>,
    pub subject: String,
    pub body: String,
    pub send_policy: Option<EmailSendPolicy>,
    pub created_by: PrincipalRef,
    pub approver: Option<PrincipalRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SubmitEmailDraftRequest {
    pub organization_id: String,
    pub submitted_by: PrincipalRef,
    pub approver: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ReviewEmailDraftRequest {
    pub organization_id: String,
    pub reviewer: PrincipalRef,
    pub decision: EmailDraftReviewDecision,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SendEmailDraftRequest {
    pub organization_id: String,
    pub sent_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FinanceBudgetStatus {
    Active,
    Closed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FinanceBudgetSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub fiscal_period: String,
    pub amount: i64,
    pub currency: String,
    pub spent_amount: i64,
    pub reserved_amount: i64,
    pub owner: PrincipalRef,
    pub status: FinanceBudgetStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateFinanceBudgetRequest {
    pub organization_id: String,
    pub name: String,
    pub fiscal_period: String,
    pub amount: i64,
    pub currency: String,
    pub owner: PrincipalRef,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExpenseClaimStatus {
    Pending,
    Approved,
    Rejected,
    Paid,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExpenseClaimSummary {
    pub id: String,
    pub organization_id: String,
    pub applicant: PrincipalRef,
    pub budget_id: Option<String>,
    pub invoice_asset_ids: Vec<String>,
    pub category: String,
    pub description: Option<String>,
    pub amount: i64,
    pub currency: String,
    pub status: ExpenseClaimStatus,
    pub approver: PrincipalRef,
    pub decision_comment: Option<String>,
    pub paid_by: Option<PrincipalRef>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
    pub paid_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SubmitExpenseClaimRequest {
    pub organization_id: String,
    pub applicant: PrincipalRef,
    pub budget_id: Option<String>,
    pub invoice_asset_ids: Vec<String>,
    pub category: String,
    pub description: Option<String>,
    pub amount: i64,
    pub currency: String,
    pub approver: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FinanceReviewDecision {
    Approve,
    Reject,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProcessExpenseClaimRequest {
    pub organization_id: String,
    pub approver: PrincipalRef,
    pub decision: FinanceReviewDecision,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PayExpenseClaimRequest {
    pub organization_id: String,
    pub paid_by: PrincipalRef,
    pub payment_reference: Option<String>,
    #[serde(default)]
    pub payment_connector: Option<String>,
    #[serde(default)]
    pub provider_transaction_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProcurementRequestStatus {
    Pending,
    Approved,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProcurementRequestSummary {
    pub id: String,
    pub organization_id: String,
    pub requester: PrincipalRef,
    pub budget_id: Option<String>,
    pub contract_asset_id: Option<String>,
    pub vendor_name: String,
    pub description: String,
    pub amount: i64,
    pub currency: String,
    pub status: ProcurementRequestStatus,
    pub approver: PrincipalRef,
    pub decision_comment: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SubmitProcurementRequestRequest {
    pub organization_id: String,
    pub requester: PrincipalRef,
    pub budget_id: Option<String>,
    pub contract_asset_id: Option<String>,
    pub vendor_name: String,
    pub description: String,
    pub amount: i64,
    pub currency: String,
    pub approver: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProcessProcurementRequestRequest {
    pub organization_id: String,
    pub approver: PrincipalRef,
    pub decision: FinanceReviewDecision,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeviceTrustLevel {
    Untrusted,
    Trusted,
    Revoked,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DeviceSummary {
    pub id: String,
    pub organization_id: String,
    pub principal: PrincipalRef,
    pub device_name: Option<String>,
    pub device_type: Option<String>,
    pub fingerprint: String,
    pub trust_level: DeviceTrustLevel,
    pub last_ip: Option<String>,
    pub last_seen_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BindDeviceRequest {
    pub organization_id: String,
    pub principal: PrincipalRef,
    pub device_name: Option<String>,
    pub device_type: Option<String>,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct TrustDeviceRequest {
    pub organization_id: String,
    pub device_id: String,
    pub trust_level: DeviceTrustLevel,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SessionSummary {
    pub id: String,
    pub organization_id: String,
    pub principal: PrincipalRef,
    pub device_id: Option<String>,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub last_active_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ForceLogoutRequest {
    pub organization_id: String,
    pub session_id: String,
    pub reason: Option<String>,
    pub forced_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RiskAlertSeverity {
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RiskAlertSummary {
    pub id: String,
    pub organization_id: String,
    pub principal: Option<PrincipalRef>,
    pub alert_type: String,
    pub severity: RiskAlertSeverity,
    pub description: String,
    pub ip_address: Option<String>,
    pub is_resolved: bool,
    pub resolved_by: Option<PrincipalRef>,
    pub created_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

// ── T3: IM / Bot / Card ──

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConversationType {
    Direct,
    Group,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ConversationSummary {
    pub id: String,
    pub organization_id: String,
    pub conversation_type: ConversationType,
    pub name: Option<String>,
    pub members: Vec<PrincipalRef>,
    pub last_message_id: Option<String>,
    pub last_message_preview: Option<String>,
    pub is_muted: bool,
    pub is_pinned: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateDirectConversationRequest {
    pub organization_id: String,
    pub initiator: PrincipalRef,
    pub target: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateGroupConversationRequest {
    pub organization_id: String,
    pub name: Option<String>,
    pub members: Vec<PrincipalRef>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateConversationRequest {
    pub organization_id: String,
    pub conversation_id: String,
    pub is_muted: Option<bool>,
    pub is_pinned: Option<bool>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MessageType {
    Text,
    Image,
    File,
    Audio,
    Video,
    Card,
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MessageSummary {
    pub id: String,
    pub organization_id: String,
    pub conversation_id: String,
    pub sender: PrincipalRef,
    pub message_type: MessageType,
    pub content: serde_json::Value,
    pub quoted_message_id: Option<String>,
    pub is_recalled: bool,
    pub read_by: Vec<PrincipalRef>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SendMessageRequest {
    pub organization_id: String,
    pub conversation_id: String,
    pub sender: PrincipalRef,
    pub message_type: MessageType,
    pub content: serde_json::Value,
    pub quoted_message_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RecallMessageRequest {
    pub organization_id: String,
    pub message_id: String,
    pub recalled_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BotStatus {
    Active,
    Disabled,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BotSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub description: Option<String>,
    pub avatar_url: Option<String>,
    pub status: BotStatus,
    pub owner: PrincipalRef,
    pub permissions: Vec<String>,
    pub installed_conversations: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateBotRequest {
    pub organization_id: String,
    pub name: String,
    pub description: Option<String>,
    pub avatar_url: Option<String>,
    pub owner: PrincipalRef,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct InstallBotRequest {
    pub organization_id: String,
    pub bot_id: String,
    pub conversation_id: String,
    pub installed_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UninstallBotRequest {
    pub organization_id: String,
    pub bot_id: String,
    pub conversation_id: String,
    pub uninstalled_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CardTemplateSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub schema: serde_json::Value,
    pub actions: Vec<CardActionDef>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CardActionDef {
    pub action_key: String,
    pub label: String,
    pub action_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateCardTemplateRequest {
    pub organization_id: String,
    pub name: String,
    pub schema: serde_json::Value,
    pub actions: Vec<CardActionDef>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SendCardRequest {
    pub organization_id: String,
    pub conversation_id: String,
    pub template_id: String,
    pub data: serde_json::Value,
    pub sender: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CardInstanceSummary {
    pub id: String,
    pub organization_id: String,
    pub template_id: String,
    pub conversation_id: String,
    pub message_id: Option<String>,
    pub data: serde_json::Value,
    pub sender: Option<PrincipalRef>,
    pub created_at: DateTime<Utc>,
    pub last_callback_action_key: Option<String>,
    pub last_callback_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CardCallbackRequest {
    pub organization_id: String,
    pub card_instance_id: String,
    pub action_key: String,
    pub actor: PrincipalRef,
    pub data: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CardCallbackSummary {
    pub id: String,
    pub organization_id: String,
    pub card_instance_id: String,
    pub template_id: String,
    pub conversation_id: String,
    pub source_message_id: Option<String>,
    pub callback_message_id: String,
    pub action_key: String,
    pub action_type: String,
    pub actor: PrincipalRef,
    pub data: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

// ── T4: Document Knowledge Enhancement ──

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DocumentVersionSummary {
    pub id: String,
    pub document_id: String,
    pub organization_id: String,
    pub version: i32,
    pub content_hash: Option<String>,
    pub changed_by: PrincipalRef,
    pub change_summary: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateDocumentVersionRequest {
    pub organization_id: String,
    pub document_id: String,
    pub content_hash: Option<String>,
    pub changed_by: PrincipalRef,
    pub change_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RestoreDocumentVersionRequest {
    pub organization_id: String,
    pub document_id: String,
    pub version: i32,
    pub restored_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShareLinkStatus {
    Active,
    Expired,
    Revoked,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ShareLinkSummary {
    pub id: String,
    pub organization_id: String,
    pub resource_type: String,
    pub resource_id: String,
    pub token: String,
    pub status: ShareLinkStatus,
    pub expires_at: Option<DateTime<Utc>>,
    pub password: Option<String>,
    pub allow_download: bool,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateShareLinkRequest {
    pub organization_id: String,
    pub resource_type: String,
    pub resource_id: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub password: Option<String>,
    pub allow_download: bool,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RevokeShareLinkRequest {
    pub organization_id: String,
    pub share_link_id: String,
    pub revoked_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct GlobalSearchRequest {
    pub organization_id: String,
    pub query: String,
    pub resource_types: Option<Vec<String>>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
    pub principal: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct GlobalSearchResultItem {
    pub resource_type: String,
    pub resource_id: String,
    pub title: String,
    pub snippet: Option<String>,
    pub score: f64,
    pub highlights: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct GlobalSearchResponse {
    pub organization_id: String,
    pub query: String,
    pub total: usize,
    pub items: Vec<GlobalSearchResultItem>,
}

// ── T5: OA Enhancement ──

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExportAnnouncementRequest {
    pub organization_id: String,
    pub announcement_ids: Vec<String>,
    pub format: String,
    pub exported_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExportResult {
    pub id: String,
    pub organization_id: String,
    pub export_type: String,
    pub status: String,
    pub download_url: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FormFieldDef {
    pub field_key: String,
    pub field_type: String,
    pub label: String,
    pub required: bool,
    #[serde(default)]
    pub default_value: Option<serde_json::Value>,
    pub options: Option<serde_json::Value>,
    pub validation_rules: Option<serde_json::Value>,
    pub linkage_rules: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FormTemplateSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub fields: Vec<FormFieldDef>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateFormTemplateRequest {
    pub organization_id: String,
    pub name: String,
    pub fields: Vec<FormFieldDef>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FormFieldLibraryItemSummary {
    pub id: String,
    pub organization_id: String,
    pub field_key: String,
    pub label: String,
    pub control_type: String,
    pub field: FormFieldDef,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateFormFieldLibraryItemRequest {
    pub organization_id: String,
    pub control_type: String,
    pub field: FormFieldDef,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FormFillLinkSummary {
    pub id: String,
    pub organization_id: String,
    pub template_id: String,
    pub token: String,
    pub status: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateFormFillLinkRequest {
    pub organization_id: String,
    pub template_id: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PublicFormFillLinkSummary {
    pub token: String,
    pub status: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub template: FormTemplateSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SubmitFormFillLinkRequest {
    pub form_data: serde_json::Value,
    pub submitted_by: Option<PrincipalRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FormSubmissionSummary {
    pub id: String,
    pub organization_id: String,
    pub template_id: String,
    pub submitted_by: PrincipalRef,
    pub form_data: serde_json::Value,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateFormSubmissionRequest {
    pub organization_id: String,
    pub template_id: String,
    pub form_data: serde_json::Value,
    pub submitted_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FormSubmissionExportSummary {
    pub organization_id: String,
    pub template_id: Option<String>,
    pub export_format: String,
    pub row_count: usize,
    pub generated_at: DateTime<Utc>,
    pub submissions: Vec<FormSubmissionSummary>,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowNodeType {
    Approver,
    Condition,
    Countersign,
    Cc,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkflowNodeDef {
    pub node_key: String,
    pub node_type: WorkflowNodeType,
    pub name: String,
    pub approver_principal: Option<PrincipalRef>,
    pub approver_role_id: Option<String>,
    pub condition_expression: Option<serde_json::Value>,
    pub next_nodes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkflowDef {
    pub nodes: Vec<WorkflowNodeDef>,
    pub entry_node: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RemindApprovalRequest {
    pub organization_id: String,
    pub approval_id: String,
    pub reminded_by: PrincipalRef,
    #[serde(default)]
    pub cc_recipients: Vec<PrincipalRef>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ArchiveApprovalRequest {
    pub organization_id: String,
    pub approval_id: String,
    pub archived_by: PrincipalRef,
}

// ── T6: HR Enhancement ──

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TripStatus {
    Pending,
    Approved,
    Rejected,
    Cancelled,
    Completed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct TripRequestSummary {
    pub id: String,
    pub organization_id: String,
    pub applicant: PrincipalRef,
    pub destination: String,
    pub purpose: Option<String>,
    pub start_date: chrono::NaiveDate,
    pub end_date: chrono::NaiveDate,
    pub status: TripStatus,
    pub approver: Option<PrincipalRef>,
    pub approved_by: Option<PrincipalRef>,
    pub decision_comment: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateTripRequestRequest {
    pub organization_id: String,
    pub applicant: PrincipalRef,
    pub destination: String,
    pub purpose: Option<String>,
    pub start_date: chrono::NaiveDate,
    pub end_date: chrono::NaiveDate,
    #[serde(default)]
    pub approver: Option<PrincipalRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProcessTripRequestRequest {
    pub decision: TripStatus,
    pub comment: Option<String>,
    pub acted_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OvertimeStatus {
    Pending,
    Approved,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct OvertimeRequestSummary {
    pub id: String,
    pub organization_id: String,
    pub applicant: PrincipalRef,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub reason: Option<String>,
    pub status: OvertimeStatus,
    pub approver: Option<PrincipalRef>,
    pub approved_by: Option<PrincipalRef>,
    pub decision_comment: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateOvertimeRequestRequest {
    pub organization_id: String,
    pub applicant: PrincipalRef,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub reason: Option<String>,
    #[serde(default)]
    pub approver: Option<PrincipalRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProcessOvertimeRequestRequest {
    pub decision: OvertimeStatus,
    pub comment: Option<String>,
    pub acted_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AttendanceGroupSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub members: Vec<PrincipalRef>,
    pub shift_template_id: Option<String>,
    pub work_days: Vec<i32>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateAttendanceGroupRequest {
    pub organization_id: String,
    pub name: String,
    pub members: Vec<PrincipalRef>,
    pub shift_template_id: Option<String>,
    pub work_days: Vec<i32>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ShiftTemplateSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub on_duty_time: String,
    pub off_duty_time: String,
    pub late_threshold_minutes: Option<i32>,
    pub early_leave_threshold_minutes: Option<i32>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateShiftTemplateRequest {
    pub organization_id: String,
    pub name: String,
    pub on_duty_time: String,
    pub off_duty_time: String,
    pub late_threshold_minutes: Option<i32>,
    pub early_leave_threshold_minutes: Option<i32>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EmployeeDocumentSummary {
    pub id: String,
    pub organization_id: String,
    pub employee_profile_id: String,
    pub document_type: String,
    pub document_name: String,
    pub file_url: Option<String>,
    pub expiry_date: Option<chrono::NaiveDate>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BindEmployeeDocumentRequest {
    pub organization_id: String,
    pub employee_profile_id: String,
    pub document_type: String,
    pub document_name: String,
    pub file_url: Option<String>,
    pub expiry_date: Option<chrono::NaiveDate>,
    pub bound_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssetStatus {
    Available,
    Allocated,
    Returned,
    Retired,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AssetSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub asset_code: String,
    pub category: Option<String>,
    pub status: AssetStatus,
    pub allocated_to: Option<PrincipalRef>,
    pub allocated_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AllocateAssetRequest {
    pub organization_id: String,
    pub asset_id: String,
    pub allocated_to: PrincipalRef,
    pub allocated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ReturnAssetRequest {
    pub organization_id: String,
    pub asset_id: String,
    pub returned_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct VisitorSummary {
    pub id: String,
    pub organization_id: String,
    pub visitor_name: String,
    pub visitor_phone: Option<String>,
    pub host: PrincipalRef,
    pub purpose: Option<String>,
    pub visit_date: chrono::NaiveDate,
    pub check_in_at: Option<DateTime<Utc>>,
    pub check_out_at: Option<DateTime<Utc>>,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RegisterVisitorRequest {
    pub organization_id: String,
    pub visitor_name: String,
    pub visitor_phone: Option<String>,
    pub host: PrincipalRef,
    pub purpose: Option<String>,
    pub visit_date: chrono::NaiveDate,
    pub registered_by: PrincipalRef,
}

// ── T7: Project Enhancement ──

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkItemType {
    Requirement,
    Bug,
    Task,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkItemStatus {
    Backlog,
    Todo,
    InProgress,
    Done,
    Closed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WorkItemSummary {
    pub id: String,
    pub organization_id: String,
    pub project_id: String,
    pub item_type: WorkItemType,
    pub title: String,
    pub description: Option<String>,
    pub status: WorkItemStatus,
    pub priority: TaskPriority,
    pub assignee: Option<PrincipalRef>,
    pub parent_id: Option<String>,
    pub children: Vec<String>,
    pub dependencies: Vec<String>,
    pub due_date: Option<chrono::NaiveDate>,
    pub tags: Vec<String>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateWorkItemRequest {
    pub organization_id: String,
    pub project_id: String,
    pub item_type: WorkItemType,
    pub title: String,
    pub description: Option<String>,
    pub priority: Option<TaskPriority>,
    pub assignee: Option<PrincipalRef>,
    pub parent_id: Option<String>,
    pub dependencies: Vec<String>,
    pub due_date: Option<chrono::NaiveDate>,
    pub tags: Vec<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateWorkItemRequest {
    pub organization_id: String,
    pub work_item_id: String,
    pub status: Option<WorkItemStatus>,
    pub priority: Option<TaskPriority>,
    pub assignee: Option<PrincipalRef>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub due_date: Option<chrono::NaiveDate>,
    pub tags: Option<Vec<String>>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MilestoneStatus {
    Planned,
    InProgress,
    Completed,
    Overdue,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MilestoneSummary {
    pub id: String,
    pub organization_id: String,
    pub project_id: String,
    pub name: String,
    pub description: Option<String>,
    pub target_date: chrono::NaiveDate,
    pub status: MilestoneStatus,
    pub work_item_ids: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateMilestoneRequest {
    pub organization_id: String,
    pub project_id: String,
    pub name: String,
    pub description: Option<String>,
    pub target_date: chrono::NaiveDate,
    pub work_item_ids: Vec<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct OkrObjectiveSummary {
    pub id: String,
    pub organization_id: String,
    pub project_id: Option<String>,
    pub title: String,
    pub owner: PrincipalRef,
    pub key_results: Vec<OkrKeyResult>,
    pub progress: f64,
    pub quarter: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct OkrKeyResult {
    pub id: String,
    pub description: String,
    pub target_value: f64,
    pub current_value: f64,
    pub unit: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateOkrObjectiveRequest {
    pub organization_id: String,
    pub project_id: Option<String>,
    pub title: String,
    pub owner: PrincipalRef,
    pub key_results: Vec<OkrKeyResult>,
    pub quarter: String,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PerformanceKpiStatus {
    Draft,
    Active,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PerformanceReviewStatus {
    Draft,
    InProgress,
    Completed,
    Archived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PerformanceOneOnOneStatus {
    Scheduled,
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PerformanceKpiSummary {
    pub id: String,
    pub organization_id: String,
    pub period: String,
    pub employee: PrincipalRef,
    pub manager: PrincipalRef,
    pub title: String,
    pub metric_key: String,
    pub target_value: f64,
    pub current_value: f64,
    pub unit: Option<String>,
    pub weight: f64,
    pub status: PerformanceKpiStatus,
    pub source_objective_id: Option<String>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreatePerformanceKpiRequest {
    pub organization_id: String,
    pub period: String,
    pub employee: PrincipalRef,
    pub manager: PrincipalRef,
    pub title: String,
    pub metric_key: String,
    pub target_value: f64,
    pub current_value: Option<f64>,
    pub unit: Option<String>,
    pub weight: f64,
    pub source_objective_id: Option<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PerformanceReviewSummary {
    pub id: String,
    pub organization_id: String,
    pub period: String,
    pub employee: PrincipalRef,
    pub manager: PrincipalRef,
    pub status: PerformanceReviewStatus,
    pub overall_score: Option<f64>,
    pub summary: Option<String>,
    pub strengths: Vec<String>,
    pub improvements: Vec<String>,
    pub kpi_ids: Vec<String>,
    pub objective_ids: Vec<String>,
    pub bonus_coefficient_id: Option<String>,
    pub created_by: PrincipalRef,
    pub completed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreatePerformanceReviewRequest {
    pub organization_id: String,
    pub period: String,
    pub employee: PrincipalRef,
    pub manager: PrincipalRef,
    pub kpi_ids: Vec<String>,
    pub objective_ids: Vec<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CompletePerformanceReviewRequest {
    pub organization_id: String,
    pub completed_by: PrincipalRef,
    pub overall_score: f64,
    pub summary: String,
    pub strengths: Vec<String>,
    pub improvements: Vec<String>,
    pub bonus_coefficient: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PerformanceOneOnOneSummary {
    pub id: String,
    pub organization_id: String,
    pub period: String,
    pub employee: PrincipalRef,
    pub manager: PrincipalRef,
    pub scheduled_for: chrono::NaiveDate,
    pub status: PerformanceOneOnOneStatus,
    pub agenda: Vec<String>,
    pub notes: Option<String>,
    pub action_items: Vec<String>,
    pub created_by: PrincipalRef,
    pub completed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreatePerformanceOneOnOneRequest {
    pub organization_id: String,
    pub period: String,
    pub employee: PrincipalRef,
    pub manager: PrincipalRef,
    pub scheduled_for: chrono::NaiveDate,
    pub agenda: Vec<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CompletePerformanceOneOnOneRequest {
    pub organization_id: String,
    pub completed_by: PrincipalRef,
    pub notes: String,
    pub action_items: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PerformanceBonusCoefficientSummary {
    pub id: String,
    pub organization_id: String,
    pub period: String,
    pub employee: PrincipalRef,
    pub manager: PrincipalRef,
    pub coefficient: f64,
    pub reason: Option<String>,
    pub review_id: Option<String>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SetPerformanceBonusCoefficientRequest {
    pub organization_id: String,
    pub period: String,
    pub employee: PrincipalRef,
    pub manager: PrincipalRef,
    pub coefficient: f64,
    pub reason: Option<String>,
    pub review_id: Option<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PerformanceDirectReportSummary {
    pub employee: PrincipalRef,
    pub kpis: Vec<PerformanceKpiSummary>,
    pub reviews: Vec<PerformanceReviewSummary>,
    pub one_on_ones: Vec<PerformanceOneOnOneSummary>,
    pub latest_review: Option<PerformanceReviewSummary>,
    pub latest_bonus: Option<PerformanceBonusCoefficientSummary>,
    pub objectives_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PerformanceManagerReportResponse {
    pub organization_id: String,
    pub period: String,
    pub manager: PrincipalRef,
    pub direct_report_count: usize,
    pub kpi_count: usize,
    pub review_count: usize,
    pub completed_review_count: usize,
    pub average_score: Option<f64>,
    pub average_bonus_coefficient: Option<f64>,
    pub overdue_review_count: usize,
    pub one_on_one_count: usize,
    pub completed_one_on_one_count: usize,
    pub reports: Vec<PerformanceDirectReportSummary>,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RiskSeverity {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RiskSummary {
    pub id: String,
    pub organization_id: String,
    pub project_id: String,
    pub title: String,
    pub description: Option<String>,
    pub severity: RiskSeverity,
    pub mitigation: Option<String>,
    pub owner: Option<PrincipalRef>,
    pub is_resolved: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateRiskRequest {
    pub organization_id: String,
    pub project_id: String,
    pub title: String,
    pub description: Option<String>,
    pub severity: RiskSeverity,
    pub mitigation: Option<String>,
    pub owner: Option<PrincipalRef>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RetroSummary {
    pub id: String,
    pub organization_id: String,
    pub project_id: String,
    pub title: String,
    pub went_well: Vec<String>,
    pub to_improve: Vec<String>,
    pub action_items: Vec<String>,
    pub participants: Vec<PrincipalRef>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateRetroRequest {
    pub organization_id: String,
    pub project_id: String,
    pub title: String,
    pub went_well: Vec<String>,
    pub to_improve: Vec<String>,
    pub action_items: Vec<String>,
    pub participants: Vec<PrincipalRef>,
    pub created_by: PrincipalRef,
}

// ── T8: Developer Console / Open Platform ──

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WebhookSummary {
    pub id: String,
    pub organization_id: String,
    pub url: String,
    pub events: Vec<String>,
    pub secret: Option<String>,
    pub is_active: bool,
    pub last_delivery_status: Option<String>,
    pub last_delivery_at: Option<DateTime<Utc>>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateWebhookRequest {
    pub organization_id: String,
    pub url: String,
    pub events: Vec<String>,
    pub secret: Option<String>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateWebhookRequest {
    pub organization_id: String,
    pub webhook_id: String,
    pub url: Option<String>,
    pub events: Option<Vec<String>>,
    pub is_active: Option<bool>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WebhookDeliveryStatus {
    Queued,
    Delivered,
    Failed,
    Suppressed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WebhookDeliverySummary {
    pub id: String,
    pub organization_id: String,
    pub webhook_id: String,
    pub event_type: String,
    pub idempotency_key: String,
    pub payload: serde_json::Value,
    pub signature: String,
    pub status: WebhookDeliveryStatus,
    pub attempt_count: u32,
    pub last_status_code: Option<u16>,
    pub last_response_body: Option<String>,
    pub last_error: Option<String>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub delivered_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateWebhookDeliveryRequest {
    pub organization_id: String,
    pub event_type: String,
    pub idempotency_key: String,
    pub payload: serde_json::Value,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CompleteWebhookDeliveryRequest {
    pub organization_id: String,
    pub delivery_id: String,
    pub status: WebhookDeliveryStatus,
    pub status_code: Option<u16>,
    pub response_body: Option<String>,
    pub error: Option<String>,
    pub processed_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct QuotaSummary {
    pub id: String,
    pub organization_id: String,
    pub resource_type: String,
    pub limit: i64,
    pub used: i64,
    pub period: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SetQuotaRequest {
    pub organization_id: String,
    pub resource_type: String,
    pub limit: i64,
    pub period: String,
    pub set_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ConsumeQuotaRequest {
    pub organization_id: String,
    pub resource_type: String,
    pub amount: u32,
    pub idempotency_key: String,
    pub consumed_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct QuotaConsumptionResult {
    pub id: String,
    pub organization_id: String,
    pub quota_id: Option<String>,
    pub resource_type: String,
    pub amount: u32,
    pub allowed: bool,
    pub limit: Option<i64>,
    pub used: Option<i64>,
    pub remaining: Option<i64>,
    pub reason: Option<String>,
    pub idempotency_key: String,
    pub consumed_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EventSubscriptionSummary {
    pub id: String,
    pub organization_id: String,
    pub app_id: Option<String>,
    pub topic: String,
    pub endpoint_url: Option<String>,
    pub subscription_type: String,
    pub is_active: bool,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateEventSubscriptionRequest {
    pub organization_id: String,
    pub app_id: Option<String>,
    pub topic: String,
    pub endpoint_url: Option<String>,
    pub subscription_type: String,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LowCodePageSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub schema: serde_json::Value,
    pub published_version: Option<i32>,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateLowCodePageRequest {
    pub organization_id: String,
    pub name: String,
    pub schema: serde_json::Value,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LowCodePageVersionSummary {
    pub id: String,
    pub organization_id: String,
    pub page_id: String,
    pub version: i32,
    pub schema: serde_json::Value,
    pub status: String,
    pub created_by: PrincipalRef,
    pub published_by: Option<PrincipalRef>,
    pub created_at: DateTime<Utc>,
    pub published_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PublishLowCodePageVersionRequest {
    pub organization_id: String,
    pub schema: serde_json::Value,
    pub published_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LowCodeDataModelSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub schema: serde_json::Value,
    pub views: serde_json::Value,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateLowCodeDataModelRequest {
    pub organization_id: String,
    pub name: String,
    pub schema: serde_json::Value,
    pub views: Option<serde_json::Value>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LowCodeAutomationRuleStatus {
    Active,
    Paused,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LowCodeAutomationRuleSummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub trigger_type: String,
    pub trigger_config: serde_json::Value,
    pub action_config: serde_json::Value,
    pub status: LowCodeAutomationRuleStatus,
    pub created_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateLowCodeAutomationRuleRequest {
    pub organization_id: String,
    pub name: String,
    pub trigger_type: String,
    pub trigger_config: serde_json::Value,
    pub action_config: serde_json::Value,
    pub status: Option<LowCodeAutomationRuleStatus>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateLowCodeAutomationRuleStatusRequest {
    pub organization_id: String,
    pub status: LowCodeAutomationRuleStatus,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LowCodeAutomationRunStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LowCodeAutomationRunSummary {
    pub id: String,
    pub organization_id: String,
    pub rule_id: String,
    pub idempotency_key: String,
    pub trigger_payload: serde_json::Value,
    pub status: LowCodeAutomationRunStatus,
    pub result_payload: Option<serde_json::Value>,
    pub error_code: Option<String>,
    pub requested_by: PrincipalRef,
    pub completed_by: Option<PrincipalRef>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct TriggerLowCodeAutomationRunRequest {
    pub organization_id: String,
    pub idempotency_key: String,
    pub trigger_payload: serde_json::Value,
    pub requested_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CompleteLowCodeAutomationRunRequest {
    pub organization_id: String,
    pub status: LowCodeAutomationRunStatus,
    pub result_payload: Option<serde_json::Value>,
    pub error_code: Option<String>,
    pub completed_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AppMarketStatus {
    Draft,
    PendingReview,
    Published,
    Rejected,
    Deprecated,
}

fn default_app_market_entry_type() -> String {
    "app".to_string()
}

fn default_app_market_channel() -> String {
    "internal_directory".to_string()
}

fn default_app_market_visibility_scope() -> serde_json::Value {
    serde_json::json!({
        "scope": "organization",
        "allowed_principal_ids": [],
        "allowed_role_ids": []
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AppMarketEntrySummary {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub description: Option<String>,
    #[serde(default = "default_app_market_entry_type")]
    pub entry_type: String,
    #[serde(default = "default_app_market_channel")]
    pub channel: String,
    #[serde(default = "default_app_market_visibility_scope")]
    pub visibility_scope: serde_json::Value,
    #[serde(default)]
    pub agent_manifest: Option<serde_json::Value>,
    pub category: Option<String>,
    pub icon_url: Option<String>,
    pub status: AppMarketStatus,
    pub version: Option<String>,
    pub published_by: Option<PrincipalRef>,
    pub reviewed_by: Option<PrincipalRef>,
    pub review_note: Option<String>,
    pub reviewed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PublishAppToMarketRequest {
    pub organization_id: String,
    pub name: String,
    pub description: Option<String>,
    pub entry_type: Option<String>,
    pub channel: Option<String>,
    pub visibility_scope: Option<serde_json::Value>,
    pub agent_manifest: Option<serde_json::Value>,
    pub category: Option<String>,
    pub icon_url: Option<String>,
    pub version: Option<String>,
    pub published_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AppMarketReviewDecision {
    Approve,
    Reject,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ReviewAppMarketEntryRequest {
    pub organization_id: String,
    pub decision: AppMarketReviewDecision,
    pub reason: Option<String>,
    pub reviewed_by: PrincipalRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AppMarketInstallStatus {
    Installed,
    Uninstalled,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AppMarketInstallSummary {
    pub id: String,
    pub organization_id: String,
    pub entry_id: String,
    pub app_name: String,
    pub version: String,
    pub status: AppMarketInstallStatus,
    pub installed_by: PrincipalRef,
    pub uninstalled_by: Option<PrincipalRef>,
    pub installed_at: DateTime<Utc>,
    pub uninstalled_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct InstallAppMarketEntryRequest {
    pub organization_id: String,
    pub installed_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UninstallAppMarketEntryRequest {
    pub organization_id: String,
    pub uninstalled_by: PrincipalRef,
}

// ── T9: Security Governance ──

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExportApprovalStatus {
    Pending,
    Approved,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExportApprovalSummary {
    pub id: String,
    pub organization_id: String,
    pub requester: PrincipalRef,
    pub resource_type: String,
    pub resource_ids: Vec<String>,
    pub format: String,
    pub status: ExportApprovalStatus,
    pub approved_by: Option<PrincipalRef>,
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RequestExportApprovalRequest {
    pub organization_id: String,
    pub requester: PrincipalRef,
    pub resource_type: String,
    pub resource_ids: Vec<String>,
    pub format: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProcessExportApprovalRequest {
    pub organization_id: String,
    pub action: ApprovalActionDecision,
    pub processed_by: PrincipalRef,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BackupStatus {
    InProgress,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BackupVerificationStatus {
    Pending,
    Verified,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BackupRestoreMode {
    Rehearsal,
    Restore,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BackupSummary {
    pub id: String,
    pub organization_id: String,
    pub backup_type: String,
    pub status: BackupStatus,
    pub storage_backend: Option<String>,
    pub size_bytes: Option<i64>,
    pub storage_path: Option<String>,
    pub checksum_sha256: Option<String>,
    pub verification_status: BackupVerificationStatus,
    pub evidence_refs: Vec<String>,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub remote_verified_at: Option<DateTime<Utc>>,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BackupRestoreSummary {
    pub id: String,
    pub organization_id: String,
    pub backup_id: String,
    pub restore_mode: BackupRestoreMode,
    pub status: BackupStatus,
    pub restored_by: PrincipalRef,
    pub evidence_refs: Vec<String>,
    pub rehearsal_notes: Option<String>,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BackupAuditReportSummary {
    pub organization_id: String,
    pub generated_at: DateTime<Utc>,
    pub backups: Vec<BackupSummary>,
    pub restores: Vec<BackupRestoreSummary>,
    pub audit_entries: Vec<AuditLogEntry>,
    pub missing_audit_backup_ids: Vec<String>,
    pub missing_audit_restore_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateBackupRequest {
    pub organization_id: String,
    pub backup_type: String,
    pub requested_by: PrincipalRef,
    pub storage_backend: Option<String>,
    pub storage_path: Option<String>,
    pub checksum_sha256: Option<String>,
    pub size_bytes: Option<i64>,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RestoreBackupRequest {
    pub organization_id: String,
    pub backup_id: String,
    pub restored_by: PrincipalRef,
    pub restore_mode: Option<BackupRestoreMode>,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
    pub rehearsal_notes: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseGovernanceStatus {
    Draft,
    Canary,
    Rolling,
    Full,
    RolledBack,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ReleaseGovernanceSummary {
    pub id: String,
    pub organization_id: String,
    pub service_name: String,
    pub version: String,
    pub status: ReleaseGovernanceStatus,
    pub canary_percentage: Option<i32>,
    pub circuit_breaker_threshold: Option<f64>,
    pub rate_limit_rps: Option<i64>,
    pub deployed_by: PrincipalRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateReleaseGovernanceRequest {
    pub organization_id: String,
    pub service_name: String,
    pub version: String,
    pub canary_percentage: Option<i32>,
    pub circuit_breaker_threshold: Option<f64>,
    pub rate_limit_rps: Option<i64>,
    pub deployed_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateReleaseGovernanceRequest {
    pub organization_id: String,
    pub release_id: String,
    pub status: Option<ReleaseGovernanceStatus>,
    pub canary_percentage: Option<i32>,
    pub circuit_breaker_threshold: Option<f64>,
    pub rate_limit_rps: Option<i64>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AdminDelegateSummary {
    pub id: String,
    pub organization_id: String,
    pub delegate: PrincipalRef,
    pub scope: String,
    pub permissions: Vec<String>,
    pub delegated_by: PrincipalRef,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AdminSubaccountSummary {
    pub account_id: String,
    pub organization_id: String,
    pub email: String,
    pub phone: Option<String>,
    pub display_name: Option<String>,
    pub account_status: String,
    pub member_id: String,
    pub role: OrganizationMemberRole,
    pub member_status: OrganizationMemberStatus,
    pub joined_at: DateTime<Utc>,
    pub last_session_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateAdminSubaccountRequest {
    pub organization_id: String,
    pub email: String,
    pub phone: Option<String>,
    pub display_name: Option<String>,
    pub temporary_password: String,
    pub role: OrganizationMemberRole,
    pub created_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateAdminSubaccountStatusRequest {
    pub organization_id: String,
    pub account_id: String,
    pub account_status: String,
    pub member_status: Option<OrganizationMemberStatus>,
    pub reason: Option<String>,
    pub updated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ResetAdminSubaccountPasswordRequest {
    pub organization_id: String,
    pub account_id: String,
    pub temporary_password: String,
    pub reset_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DelegateAdminRequest {
    pub organization_id: String,
    pub delegate: PrincipalRef,
    pub scope: String,
    pub permissions: Vec<String>,
    pub delegated_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RevokeAdminDelegateRequest {
    pub organization_id: String,
    pub delegate_id: String,
    pub revoked_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FieldMaskingRuleSummary {
    pub id: String,
    pub organization_id: String,
    pub resource_type: String,
    pub field_path: String,
    pub masking_strategy: String,
    pub applies_to_roles: Vec<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateFieldMaskingRuleRequest {
    pub organization_id: String,
    pub resource_type: String,
    pub field_path: String,
    pub masking_strategy: String,
    pub applies_to_roles: Vec<String>,
    pub created_by: PrincipalRef,
}

// Search types for ecomm infra-search compatibility
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SearchQueryRequest {
    pub keyword: String,
    pub scene: Option<String>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub category_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SearchResultItemData {
    pub spu_id: String,
    pub merchant_id: String,
    pub category_id: String,
    pub title: String,
    pub status: String,
    pub score: f64,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SearchSuggestItemData {
    pub keyword: String,
    pub matched_spu_id: Option<String>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SearchQueryData {
    pub keyword: String,
    pub scene: Option<String>,
    pub total: usize,
    pub page: u32,
    pub page_size: u32,
    pub items: Vec<SearchResultItemData>,
    pub engine: String,
}
