//! Root EnterpriseOS · 错误类型（仅契约层基础错误；业务/HTTP 错误留产品层）

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use utoipa::ToSchema;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema, Error,
)]
#[serde(rename_all = "snake_case")]
pub enum RootEosError {
    #[error("account id is required")]
    EmptyAccountId,
    #[error("organization id is required")]
    EmptyOrganizationId,
    #[error("entitlement id is required")]
    EmptyEntitlementId,
    #[error("license id is required")]
    EmptyLicenseId,
    #[error("customer instance id is required")]
    EmptyCustomerInstanceId,
    #[error("activation session id is required")]
    EmptyActivationSessionId,
    #[error("activation token is required")]
    EmptyActivationToken,
    #[error("ttl seconds must be positive when provided")]
    InvalidTtlSeconds,
    #[error("scope payload is invalid")]
    InvalidScope,
}

impl RootEosError {
    pub fn code(self) -> &'static str {
        match self {
            RootEosError::EmptyAccountId => "root_eos.empty_account_id",
            RootEosError::EmptyOrganizationId => "root_eos.empty_organization_id",
            RootEosError::EmptyEntitlementId => "root_eos.empty_entitlement_id",
            RootEosError::EmptyLicenseId => "root_eos.empty_license_id",
            RootEosError::EmptyCustomerInstanceId => "root_eos.empty_customer_instance_id",
            RootEosError::EmptyActivationSessionId => "root_eos.empty_activation_session_id",
            RootEosError::EmptyActivationToken => "root_eos.empty_activation_token",
            RootEosError::InvalidTtlSeconds => "root_eos.invalid_ttl_seconds",
            RootEosError::InvalidScope => "root_eos.invalid_scope",
        }
    }
}
