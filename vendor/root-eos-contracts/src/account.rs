//! Root EnterpriseOS · Account / Organization 主事实 Row 类型

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RootCommercialAccountRow {
    pub account_id: String,
    pub email: String,
    pub status: String,
    pub plan_id: String,
    pub source_product: String,
    pub metadata: Value,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RootCommercialOrganizationRow {
    pub organization_id: String,
    pub account_id: String,
    pub name: String,
    pub tier: String,
    pub status: String,
    pub metadata: Value,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}
