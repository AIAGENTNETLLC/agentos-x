use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntitlementContractError {
    EmptyProductCode,
    EmptyProductNamespace,
    EmptyProductVersion,
    EmptyPlanCode,
    EmptyPlanVersion,
    EmptyMappingId,
    PlanProductMismatch,
    EmptyDeliveryTargets,
    EmptySupportedDeliveryLines,
    UnsupportedDeliveryTarget,
    DuplicateDeliveryTarget,
    EmptyCapability,
    EmptySchemaVersion,
    InvalidRevision,
    InvalidPreviousRevision,
    InvalidRollbackRevision,
    EmptyRollbackId,
    EmptyRollbackReason,
    EmptyOrganizationId,
    EmptyAgentId,
    EmptyEntitlementId,
    EmptyLicenseId,
    EmptyLicenseKeyHash,
    EmptyDeliveryTokenId,
    EmptyTokenHash,
    EmptyDeliveryScope,
    InvalidQuantity,
    InvalidPrincipal,
    InvalidTimeWindow,
    MissingRevokedAt,
    MissingRedeemedAt,
    EmptyLicenseKeyId,
    EmptyLicenseSignatureAlgorithm,
    EmptyLicensePayloadHash,
    EmptyLicenseSignature,
    EmptyDeploymentFingerprintHash,
    InvalidSeatLimit,
    SeatLimitExceeded,
    InvalidGraceWindow,
    LicenseRollbackDetected,
    InvalidTransition,
}

impl EntitlementContractError {
    pub fn code(self) -> &'static str {
        match self {
            EntitlementContractError::EmptyProductCode => "entitlement.empty_product_code",
            EntitlementContractError::EmptyProductNamespace => {
                "entitlement.empty_product_namespace"
            }
            EntitlementContractError::EmptyProductVersion => "entitlement.empty_product_version",
            EntitlementContractError::EmptyPlanCode => "entitlement.empty_plan_code",
            EntitlementContractError::EmptyPlanVersion => "entitlement.empty_plan_version",
            EntitlementContractError::EmptyMappingId => "entitlement.empty_mapping_id",
            EntitlementContractError::PlanProductMismatch => "entitlement.plan_product_mismatch",
            EntitlementContractError::EmptyDeliveryTargets => "entitlement.empty_delivery_targets",
            EntitlementContractError::EmptySupportedDeliveryLines => {
                "entitlement.empty_supported_delivery_lines"
            }
            EntitlementContractError::UnsupportedDeliveryTarget => {
                "entitlement.unsupported_delivery_target"
            }
            EntitlementContractError::DuplicateDeliveryTarget => {
                "entitlement.duplicate_delivery_target"
            }
            EntitlementContractError::EmptyCapability => "entitlement.empty_capability",
            EntitlementContractError::EmptySchemaVersion => "entitlement.empty_schema_version",
            EntitlementContractError::InvalidRevision => "entitlement.invalid_revision",
            EntitlementContractError::InvalidPreviousRevision => {
                "entitlement.invalid_previous_revision"
            }
            EntitlementContractError::InvalidRollbackRevision => {
                "entitlement.invalid_rollback_revision"
            }
            EntitlementContractError::EmptyRollbackId => "entitlement.empty_rollback_id",
            EntitlementContractError::EmptyRollbackReason => "entitlement.empty_rollback_reason",
            EntitlementContractError::EmptyOrganizationId => "entitlement.empty_organization_id",
            EntitlementContractError::EmptyAgentId => "entitlement.empty_agent_id",
            EntitlementContractError::EmptyEntitlementId => "entitlement.empty_entitlement_id",
            EntitlementContractError::EmptyLicenseId => "entitlement.empty_license_id",
            EntitlementContractError::EmptyLicenseKeyHash => "entitlement.empty_license_key_hash",
            EntitlementContractError::EmptyDeliveryTokenId => "entitlement.empty_delivery_token_id",
            EntitlementContractError::EmptyTokenHash => "entitlement.empty_token_hash",
            EntitlementContractError::EmptyDeliveryScope => "entitlement.empty_delivery_scope",
            EntitlementContractError::InvalidQuantity => "entitlement.invalid_quantity",
            EntitlementContractError::InvalidPrincipal => "entitlement.invalid_principal",
            EntitlementContractError::InvalidTimeWindow => "entitlement.invalid_time_window",
            EntitlementContractError::MissingRevokedAt => "entitlement.missing_revoked_at",
            EntitlementContractError::MissingRedeemedAt => "entitlement.missing_redeemed_at",
            EntitlementContractError::EmptyLicenseKeyId => "entitlement.empty_license_key_id",
            EntitlementContractError::EmptyLicenseSignatureAlgorithm => {
                "entitlement.empty_license_signature_algorithm"
            }
            EntitlementContractError::EmptyLicensePayloadHash => {
                "entitlement.empty_license_payload_hash"
            }
            EntitlementContractError::EmptyLicenseSignature => {
                "entitlement.empty_license_signature"
            }
            EntitlementContractError::EmptyDeploymentFingerprintHash => {
                "entitlement.empty_deployment_fingerprint_hash"
            }
            EntitlementContractError::InvalidSeatLimit => "entitlement.invalid_seat_limit",
            EntitlementContractError::SeatLimitExceeded => "entitlement.seat_limit_exceeded",
            EntitlementContractError::InvalidGraceWindow => "entitlement.invalid_grace_window",
            EntitlementContractError::LicenseRollbackDetected => {
                "entitlement.license_rollback_detected"
            }
            EntitlementContractError::InvalidTransition => "entitlement.invalid_transition",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            EntitlementContractError::EmptyProductCode => "product code is required",
            EntitlementContractError::EmptyProductNamespace => "product namespace cannot be blank",
            EntitlementContractError::EmptyProductVersion => "product version cannot be blank",
            EntitlementContractError::EmptyPlanCode => "plan code is required",
            EntitlementContractError::EmptyPlanVersion => "plan version cannot be blank",
            EntitlementContractError::EmptyMappingId => "mapping id is required",
            EntitlementContractError::PlanProductMismatch => "plan product must match sale product",
            EntitlementContractError::EmptyDeliveryTargets => {
                "at least one delivery target is required"
            }
            EntitlementContractError::EmptySupportedDeliveryLines => {
                "at least one supported delivery line is required"
            }
            EntitlementContractError::UnsupportedDeliveryTarget => {
                "delivery target is not supported by the mapping"
            }
            EntitlementContractError::DuplicateDeliveryTarget => "delivery targets must be unique",
            EntitlementContractError::EmptyCapability => "required capability cannot be blank",
            EntitlementContractError::EmptySchemaVersion => "schema version is required",
            EntitlementContractError::InvalidRevision => "revision must be greater than zero",
            EntitlementContractError::InvalidPreviousRevision => {
                "previous revision must be lower than current revision"
            }
            EntitlementContractError::InvalidRollbackRevision => {
                "rollback revision must identify a different non-zero revision"
            }
            EntitlementContractError::EmptyRollbackId => "rollback id is required",
            EntitlementContractError::EmptyRollbackReason => "rollback reason is required",
            EntitlementContractError::EmptyOrganizationId => "organization id is required",
            EntitlementContractError::EmptyAgentId => "agent id is required",
            EntitlementContractError::EmptyEntitlementId => "entitlement id is required",
            EntitlementContractError::EmptyLicenseId => "license id is required",
            EntitlementContractError::EmptyLicenseKeyHash => "license key hash is required",
            EntitlementContractError::EmptyDeliveryTokenId => "delivery token id is required",
            EntitlementContractError::EmptyTokenHash => "token hash is required",
            EntitlementContractError::EmptyDeliveryScope => "delivery scope is required",
            EntitlementContractError::InvalidQuantity => "quantity must be greater than zero",
            EntitlementContractError::InvalidPrincipal => "principal is invalid",
            EntitlementContractError::InvalidTimeWindow => {
                "expiration timestamp must be after the start timestamp"
            }
            EntitlementContractError::MissingRevokedAt => {
                "revoked resources must include revoked_at"
            }
            EntitlementContractError::MissingRedeemedAt => {
                "redeemed delivery tokens must include redeemed_at"
            }
            EntitlementContractError::EmptyLicenseKeyId => "license key id is required",
            EntitlementContractError::EmptyLicenseSignatureAlgorithm => {
                "license signature algorithm is required"
            }
            EntitlementContractError::EmptyLicensePayloadHash => "license payload hash is required",
            EntitlementContractError::EmptyLicenseSignature => "license signature is required",
            EntitlementContractError::EmptyDeploymentFingerprintHash => {
                "deployment fingerprint hash is required"
            }
            EntitlementContractError::InvalidSeatLimit => "seat limit must be greater than zero",
            EntitlementContractError::SeatLimitExceeded => "active members exceed seat limit",
            EntitlementContractError::InvalidGraceWindow => {
                "grace window must extend past the license validity window"
            }
            EntitlementContractError::LicenseRollbackDetected => {
                "observed license revision cannot exceed signed contract revision"
            }
            EntitlementContractError::InvalidTransition => "status transition is not allowed",
        }
    }
}

pub(crate) fn validate_required_id(
    value: &str,
    error: EntitlementContractError,
) -> Result<(), EntitlementContractError> {
    if value.trim().is_empty() {
        Err(error)
    } else {
        Ok(())
    }
}

pub(crate) fn validate_time_window(
    valid_from: DateTime<Utc>,
    expires_at: Option<DateTime<Utc>>,
) -> Result<(), EntitlementContractError> {
    if expires_at.is_some_and(|expires_at| expires_at <= valid_from) {
        Err(EntitlementContractError::InvalidTimeWindow)
    } else {
        Ok(())
    }
}

pub(crate) fn has_expired(expires_at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    expires_at.is_some_and(|expires_at| now >= expires_at)
}
