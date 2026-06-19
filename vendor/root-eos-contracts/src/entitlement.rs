//! Root EnterpriseOS · Entitlement / License / Seat 主事实 Row 类型

use chrono::{DateTime, Utc};
use kernel_contracts::PrincipalRef;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RootCommercialEntitlementRow {
    pub entitlement_id: String,
    pub account_id: String,
    pub organization_id: Option<String>,
    pub product_line: String,
    pub plan_id: String,
    pub status: String,
    pub source_order_id: Option<String>,
    pub valid_from: Option<DateTime<Utc>>,
    pub valid_until: Option<DateTime<Utc>>,
    pub metadata: Value,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RootCommercialLicenseRow {
    pub license_id: String,
    pub entitlement_id: String,
    pub organization_id: Option<String>,
    pub status: String,
    pub seat_limit: Option<i32>,
    pub license_payload: Value,
    pub signature: Value,
    pub issued_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub grace_until: Option<DateTime<Utc>>,
    pub metadata: Value,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RootCommercialSeatRow {
    pub seat_id: String,
    pub license_id: String,
    pub organization_id: Option<String>,
    pub principal_id: String,
    pub principal_type: String,
    pub status: String,
    pub assigned_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub metadata: Value,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, ToSchema)]
pub struct RootLicenseLifecycleRefreshRequest {
    pub organization_id: String,
    pub license_id: String,
    pub recorded_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, JsonSchema, ToSchema)]
pub struct RootLicenseLifecycleRefreshResponse {
    pub license: RootCommercialLicenseRow,
    pub previous_status: String,
    pub effective_status: String,
    pub evidence_ref: String,
}
