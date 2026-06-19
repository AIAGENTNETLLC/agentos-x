//! Root EnterpriseOS · Audit Evidence · 审计证据条目（独立 Row 类型，不与 kernel-evidence 冲突）

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RootAuditEvidenceRow {
    pub audit_evidence_id: String,
    pub organization_id: Option<String>,
    pub resource_type: String,
    pub resource_id: String,
    pub evidence_kind: String,
    pub evidence_ref: String,
    pub checksum_sha256: Option<String>,
    pub recorded_by_principal_id: Option<String>,
    pub recorded_by_principal_type: Option<String>,
    pub metadata: Value,
    pub created_at: Option<DateTime<Utc>>,
}

#[derive(
    Debug, Clone, Default, Deserialize, Serialize, JsonSchema, ToSchema, utoipa::IntoParams,
)]
pub struct RootAuditEvidenceQuery {
    pub organization_id: Option<String>,
    pub resource_type: Option<String>,
    pub resource_id: Option<String>,
    pub order_id: Option<String>,
    pub tenant_id: Option<String>,
    pub principal_id: Option<String>,
    pub execution_id: Option<String>,
    pub limit: Option<i64>,
}
