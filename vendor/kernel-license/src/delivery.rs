use chrono::{DateTime, Utc};
use kernel_contracts::{AuditActor, PrincipalRef, SellableProductLine};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::entitlement::{
    EntitlementContractVersion, EntitlementRollbackRef, EntitlementSubject, PlanIdentifier,
    ProductIdentifier,
};
use crate::error::{validate_required_id, EntitlementContractError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryTokenStatus {
    Issued,
    Redeemed,
    Revoked,
    Expired,
}

impl std::fmt::Display for DeliveryTokenStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl DeliveryTokenStatus {
    /// 返回 snake_case 字符串表示（与 serde 序列化值一致）。
    pub fn as_str(self) -> &'static str {
        match self {
            DeliveryTokenStatus::Issued => "issued",
            DeliveryTokenStatus::Redeemed => "redeemed",
            DeliveryTokenStatus::Revoked => "revoked",
            DeliveryTokenStatus::Expired => "expired",
        }
    }

    pub fn can_transition_to(self, target: DeliveryTokenStatus) -> bool {
        use DeliveryTokenStatus::*;

        match self {
            Issued => matches!(target, Redeemed | Revoked | Expired),
            Redeemed => matches!(target, Revoked | Expired),
            Revoked | Expired => false,
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            DeliveryTokenStatus::Revoked | DeliveryTokenStatus::Expired
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DeliveryTokenSummary {
    pub delivery_token_id: String,
    pub entitlement_id: String,
    pub license_id: Option<String>,
    pub token_hash: String,
    pub product: ProductIdentifier,
    pub plan: PlanIdentifier,
    pub delivery_target: ProductIdentifier,
    pub issued_to: EntitlementSubject,
    pub status: DeliveryTokenStatus,
    pub delivery_scope: Vec<String>,
    pub issued_by: AuditActor,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub redeemed_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub rollback: Option<EntitlementRollbackRef>,
    pub contract_version: EntitlementContractVersion,
}

impl DeliveryTokenSummary {
    pub fn validate(&self) -> Result<(), EntitlementContractError> {
        validate_required_id(
            &self.delivery_token_id,
            EntitlementContractError::EmptyDeliveryTokenId,
        )?;
        validate_required_id(
            &self.entitlement_id,
            EntitlementContractError::EmptyEntitlementId,
        )?;
        if self
            .license_id
            .as_deref()
            .is_some_and(|license_id| license_id.trim().is_empty())
        {
            return Err(EntitlementContractError::EmptyLicenseId);
        }
        validate_required_id(&self.token_hash, EntitlementContractError::EmptyTokenHash)?;
        self.product.validate()?;
        self.plan.validate()?;
        self.delivery_target.validate()?;
        self.issued_to.validate()?;
        if self.plan.product != self.product {
            return Err(EntitlementContractError::PlanProductMismatch);
        }
        if self.delivery_scope.is_empty()
            || self
                .delivery_scope
                .iter()
                .any(|scope| scope.trim().is_empty())
        {
            return Err(EntitlementContractError::EmptyDeliveryScope);
        }
        if self.expires_at <= self.issued_at {
            return Err(EntitlementContractError::InvalidTimeWindow);
        }
        if matches!(self.status, DeliveryTokenStatus::Redeemed) && self.redeemed_at.is_none() {
            return Err(EntitlementContractError::MissingRedeemedAt);
        }
        if matches!(self.status, DeliveryTokenStatus::Revoked) && self.revoked_at.is_none() {
            return Err(EntitlementContractError::MissingRevokedAt);
        }
        self.issued_by
            .principal
            .validate()
            .map_err(|_| EntitlementContractError::InvalidPrincipal)?;
        self.contract_version.validate()?;
        if let Some(rollback) = &self.rollback {
            rollback.validate()?;
        }
        Ok(())
    }

    pub fn effective_status_at(&self, now: DateTime<Utc>) -> DeliveryTokenStatus {
        if self.status.is_terminal() {
            return self.status;
        }
        if now >= self.expires_at {
            DeliveryTokenStatus::Expired
        } else {
            self.status
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct IssueDeliveryTokenRequest {
    pub entitlement_id: String,
    pub license_id: Option<String>,
    pub product: ProductIdentifier,
    pub plan: PlanIdentifier,
    pub delivery_target: ProductIdentifier,
    pub issued_to: EntitlementSubject,
    pub delivery_scope: Vec<String>,
    pub expires_at: DateTime<Utc>,
    pub issued_by: PrincipalRef,
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DeliveryHandshakeRequest {
    pub organization_id: String,
    pub product: SellableProductLine,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DeliveryHandshakeResponse {
    pub status: DeliveryBindingStatus,
    pub binding_id: String,
    pub credential_ref: String,
    pub organization_id: String,
    pub product: SellableProductLine,
    pub accepted_at: DateTime<Utc>,
    pub context: serde_json::Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryBindingStatus {
    Bound,
    Rejected,
}

pub fn delivery_token_transition_result(
    current: DeliveryTokenStatus,
    target: DeliveryTokenStatus,
) -> Result<DeliveryTokenStatus, EntitlementContractError> {
    if current.can_transition_to(target) {
        Ok(target)
    } else {
        Err(EntitlementContractError::InvalidTransition)
    }
}
