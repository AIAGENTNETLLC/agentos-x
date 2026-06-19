//! Root EnterpriseOS · Customer Instance / Activation Session / Token 签发与激活

use chrono::{DateTime, Utc};
use kernel_contracts::PrincipalRef;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RootCustomerInstanceRow {
    pub customer_instance_id: String,
    pub organization_id: String,
    pub license_id: Option<String>,
    pub deployment_id: Option<String>,
    pub instance_id: Option<String>,
    pub status: String,
    pub health: String,
    pub region: Option<String>,
    pub endpoint_ref: Option<String>,
    pub metadata: Value,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RootActivationSessionRow {
    pub activation_session_id: String,
    pub customer_instance_id: Option<String>,
    pub license_id: Option<String>,
    pub organization_id: String,
    pub status: String,
    pub activation_token_hash: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub activated_at: Option<DateTime<Utc>>,
    pub actor_principal_id: Option<String>,
    pub actor_principal_type: Option<String>,
    pub metadata: Value,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, ToSchema)]
pub struct RootCustomerActivationTokenIssueRequest {
    pub organization_id: String,
    pub license_id: String,
    pub customer_instance_id: Option<String>,
    pub deployment_id: Option<String>,
    pub instance_id: Option<String>,
    pub region: Option<String>,
    pub endpoint_ref: Option<String>,
    pub ttl_seconds: Option<i64>,
    pub recorded_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, JsonSchema, ToSchema)]
pub struct RootCustomerActivationTokenIssueResponse {
    pub activation_session: RootActivationSessionRow,
    pub customer_instance: RootCustomerInstanceRow,
    pub activation_token: String,
    pub evidence_ref: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, ToSchema)]
pub struct RootCustomerActivationRequest {
    pub activation_session_id: String,
    pub activation_token: String,
    pub customer_instance_id: Option<String>,
    pub deployment_id: Option<String>,
    pub instance_id: Option<String>,
    pub health: Option<String>,
    pub version: Option<String>,
    pub metadata: Option<Value>,
    pub recorded_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, JsonSchema, ToSchema)]
pub struct RootCustomerActivationResponse {
    pub activation_session: RootActivationSessionRow,
    pub customer_instance: RootCustomerInstanceRow,
    pub evidence_ref: String,
    pub activated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, ToSchema)]
pub struct RootCustomerActivationRevokeRequest {
    pub activation_session_id: String,
    pub reason: Option<String>,
    pub recorded_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, JsonSchema, ToSchema)]
pub struct RootCustomerActivationRevokeResponse {
    pub activation_session: RootActivationSessionRow,
    pub customer_instance: Option<RootCustomerInstanceRow>,
    pub evidence_ref: String,
}
