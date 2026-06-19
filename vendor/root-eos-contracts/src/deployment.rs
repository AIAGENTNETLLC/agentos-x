//! Root EnterpriseOS · Deployment Authorization · 部署授权 token 签发

use chrono::{DateTime, Utc};
use kernel_contracts::PrincipalRef;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RootDeploymentAuthorizationIssueRequest {
    pub organization_id: String,
    pub license_id: String,
    pub customer_instance_id: Option<String>,
    pub scope: Option<Value>,
    pub ttl_seconds: Option<i64>,
    pub idempotency_key: Option<String>,
    pub recorded_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, JsonSchema, ToSchema)]
pub struct RootDeploymentAuthorizationIssueResponse {
    pub deployment_authorization_id: String,
    pub install_session_id: String,
    pub organization_id: String,
    pub customer_instance_id: Option<String>,
    pub license_id: String,
    pub scope: Value,
    pub status: String,
    pub deployment_token: String,
    pub evidence_ref: String,
    pub expires_at: DateTime<Utc>,
}
