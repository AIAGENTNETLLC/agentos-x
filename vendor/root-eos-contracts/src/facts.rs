//! Root EnterpriseOS · Facts Upsert / Snapshot · 批量事实写入 / 全量快照导出

use chrono::{DateTime, Utc};
use kernel_contracts::PrincipalRef;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::account::{RootCommercialAccountRow, RootCommercialOrganizationRow};
use crate::activation::{RootActivationSessionRow, RootCustomerInstanceRow};
use crate::audit::RootAuditEvidenceRow;
use crate::credential::{RootCredentialRefRow, RootOauthClientRow};
use crate::entitlement::{
    RootCommercialEntitlementRow, RootCommercialLicenseRow, RootCommercialSeatRow,
};

#[derive(Debug, Clone, Deserialize, JsonSchema, ToSchema)]
pub struct RootCommercialFactsUpsert {
    pub account: RootCommercialAccountRow,
    pub organization: Option<RootCommercialOrganizationRow>,
    #[serde(default)]
    pub entitlements: Vec<RootCommercialEntitlementRow>,
    #[serde(default)]
    pub licenses: Vec<RootCommercialLicenseRow>,
    #[serde(default)]
    pub seats: Vec<RootCommercialSeatRow>,
    #[serde(default)]
    pub customer_instances: Vec<RootCustomerInstanceRow>,
    #[serde(default)]
    pub activation_sessions: Vec<RootActivationSessionRow>,
    #[serde(default)]
    pub oauth_clients: Vec<RootOauthClientRow>,
    #[serde(default)]
    pub credential_refs: Vec<RootCredentialRefRow>,
    #[serde(default)]
    pub audit_evidence: Vec<RootAuditEvidenceRow>,
    pub recorded_by: PrincipalRef,
}

#[derive(Debug, Clone, Serialize, JsonSchema, ToSchema)]
pub struct RootCommercialFactsSnapshot {
    pub account: RootCommercialAccountRow,
    pub organizations: Vec<RootCommercialOrganizationRow>,
    pub entitlements: Vec<RootCommercialEntitlementRow>,
    pub licenses: Vec<RootCommercialLicenseRow>,
    pub seats: Vec<RootCommercialSeatRow>,
    pub customer_instances: Vec<RootCustomerInstanceRow>,
    pub activation_sessions: Vec<RootActivationSessionRow>,
    pub oauth_clients: Vec<RootOauthClientRow>,
    pub credential_refs: Vec<RootCredentialRefRow>,
    pub audit_evidence: Vec<RootAuditEvidenceRow>,
}

#[derive(Debug, Clone, Serialize, JsonSchema, ToSchema)]
pub struct RootCommercialFactsMutationResult {
    pub account_id: String,
    pub organization_id: Option<String>,
    pub entitlement_count: usize,
    pub license_count: usize,
    pub seat_count: usize,
    pub customer_instance_count: usize,
    pub activation_session_count: usize,
    pub oauth_client_count: usize,
    pub credential_ref_count: usize,
    pub audit_evidence_count: usize,
    pub updated_at: DateTime<Utc>,
}
