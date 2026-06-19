//! Root EnterpriseOS · Download Authorization Decision · 下载授权决策结果

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::activation::RootCustomerInstanceRow;
use crate::audit::RootAuditEvidenceRow;
use crate::entitlement::{RootCommercialEntitlementRow, RootCommercialLicenseRow};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RootAuthorizedDownloadDecision {
    pub allowed: bool,
    pub reason: String,
    pub account_id: String,
    pub product_line: String,
    pub artifact_kind: Option<String>,
    pub entitlement: Option<RootCommercialEntitlementRow>,
    pub license: Option<RootCommercialLicenseRow>,
    pub customer_instances: Vec<RootCustomerInstanceRow>,
    pub evidence_refs: Vec<RootAuditEvidenceRow>,
    pub decided_at: DateTime<Utc>,
}
