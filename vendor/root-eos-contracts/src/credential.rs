//! Root EnterpriseOS · OAuth Client / Credential Ref · 凭据注册与轮换

use chrono::{DateTime, Utc};
use kernel_contracts::PrincipalRef;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RootOauthClientRow {
    pub oauth_client_id: String,
    pub organization_id: String,
    pub customer_instance_id: Option<String>,
    pub client_name: String,
    pub client_id_hash: String,
    /// SHA-256 hex digest of the client secret.
    /// None on legacy rows (C1 temp scheme); must be set on all new registrations.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret_hash: Option<String>,
    pub redirect_uris: Value,
    pub scopes: Value,
    pub status: String,
    pub metadata: Value,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RootCredentialRefRow {
    pub credential_ref_id: String,
    pub organization_id: String,
    pub customer_instance_id: Option<String>,
    pub credential_ref: String,
    pub credential_kind: String,
    pub status: String,
    pub rotated_at: Option<DateTime<Utc>>,
    pub metadata: Value,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, ToSchema)]
pub struct RootCredentialRefRotateRequest {
    pub credential_ref_id: String,
    pub credential_ref: String,
    pub credential_kind: Option<String>,
    pub customer_instance_id: Option<String>,
    pub metadata: Option<Value>,
    pub recorded_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, JsonSchema, ToSchema)]
pub struct RootCredentialRefRotateResponse {
    pub credential_ref: RootCredentialRefRow,
    pub evidence_ref: String,
}
