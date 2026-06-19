use chrono::{DateTime, Utc};
use kernel_contracts::{AuditActor, PrincipalRef, SellableProductLine};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::error::{
    has_expired, validate_required_id, validate_time_window, EntitlementContractError,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProductIdentifier {
    pub product_line: SellableProductLine,
    pub product_code: String,
    pub namespace: Option<String>,
    pub version: Option<String>,
}

impl ProductIdentifier {
    pub fn new(product_line: SellableProductLine, product_code: impl Into<String>) -> Self {
        Self {
            product_line,
            product_code: product_code.into(),
            namespace: None,
            version: None,
        }
    }

    pub fn validate(&self) -> Result<(), EntitlementContractError> {
        if self.product_code.trim().is_empty() {
            return Err(EntitlementContractError::EmptyProductCode);
        }
        if self
            .namespace
            .as_deref()
            .is_some_and(|namespace| namespace.trim().is_empty())
        {
            return Err(EntitlementContractError::EmptyProductNamespace);
        }
        if self
            .version
            .as_deref()
            .is_some_and(|version| version.trim().is_empty())
        {
            return Err(EntitlementContractError::EmptyProductVersion);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlanIdentifier {
    pub product: ProductIdentifier,
    pub plan_code: String,
    pub plan_version: Option<String>,
}

impl PlanIdentifier {
    pub fn new(product: ProductIdentifier, plan_code: impl Into<String>) -> Self {
        Self {
            product,
            plan_code: plan_code.into(),
            plan_version: None,
        }
    }

    pub fn validate(&self) -> Result<(), EntitlementContractError> {
        self.product.validate()?;
        if self.plan_code.trim().is_empty() {
            return Err(EntitlementContractError::EmptyPlanCode);
        }
        if self
            .plan_version
            .as_deref()
            .is_some_and(|version| version.trim().is_empty())
        {
            return Err(EntitlementContractError::EmptyPlanVersion);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProductEntitlementMapping {
    pub mapping_id: String,
    pub sale_product: ProductIdentifier,
    pub sale_plan: PlanIdentifier,
    pub delivery_targets: Vec<ProductIdentifier>,
    pub supported_delivery_lines: Vec<SellableProductLine>,
    pub required_capabilities: Vec<String>,
    pub contract_version: EntitlementContractVersion,
}

impl ProductEntitlementMapping {
    pub fn validate(&self) -> Result<(), EntitlementContractError> {
        if self.mapping_id.trim().is_empty() {
            return Err(EntitlementContractError::EmptyMappingId);
        }
        self.sale_product.validate()?;
        self.sale_plan.validate()?;
        if self.sale_plan.product != self.sale_product {
            return Err(EntitlementContractError::PlanProductMismatch);
        }
        if self.delivery_targets.is_empty() {
            return Err(EntitlementContractError::EmptyDeliveryTargets);
        }
        if self.supported_delivery_lines.is_empty() {
            return Err(EntitlementContractError::EmptySupportedDeliveryLines);
        }
        self.contract_version.validate()?;

        for target in &self.delivery_targets {
            target.validate()?;
            if !self.supported_delivery_lines.contains(&target.product_line) {
                return Err(EntitlementContractError::UnsupportedDeliveryTarget);
            }
        }

        for (index, target) in self.delivery_targets.iter().enumerate() {
            if self
                .delivery_targets
                .iter()
                .skip(index + 1)
                .any(|candidate| candidate == target)
            {
                return Err(EntitlementContractError::DuplicateDeliveryTarget);
            }
        }

        if self
            .required_capabilities
            .iter()
            .any(|capability| capability.trim().is_empty())
        {
            return Err(EntitlementContractError::EmptyCapability);
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntitlementStatus {
    Requested,
    Granted,
    Active,
    Revoked,
    Expired,
}

impl std::fmt::Display for EntitlementStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl EntitlementStatus {
    /// 返回 snake_case 字符串表示（与 serde 序列化值一致）。
    pub fn as_str(self) -> &'static str {
        match self {
            EntitlementStatus::Requested => "requested",
            EntitlementStatus::Granted => "granted",
            EntitlementStatus::Active => "active",
            EntitlementStatus::Revoked => "revoked",
            EntitlementStatus::Expired => "expired",
        }
    }

    pub fn can_transition_to(self, target: EntitlementStatus) -> bool {
        use EntitlementStatus::*;

        match self {
            Requested => matches!(target, Granted | Revoked | Expired),
            Granted => matches!(target, Active | Revoked | Expired),
            Active => matches!(target, Revoked | Expired),
            Revoked | Expired => false,
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            EntitlementStatus::Revoked | EntitlementStatus::Expired
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntitlementLifecycleAction {
    Grant,
    Activate,
    Revoke,
    Expire,
    IssueLicense,
    RevokeLicense,
    IssueDeliveryToken,
    RedeemDeliveryToken,
    RollbackDelivery,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EntitlementContractVersion {
    pub schema_version: String,
    pub revision: u64,
    pub previous_revision: Option<u64>,
    pub rollback_of_revision: Option<u64>,
}

impl EntitlementContractVersion {
    pub fn new(schema_version: impl Into<String>, revision: u64) -> Self {
        Self {
            schema_version: schema_version.into(),
            revision,
            previous_revision: None,
            rollback_of_revision: None,
        }
    }

    pub fn validate(&self) -> Result<(), EntitlementContractError> {
        if self.schema_version.trim().is_empty() {
            return Err(EntitlementContractError::EmptySchemaVersion);
        }
        if self.revision == 0 {
            return Err(EntitlementContractError::InvalidRevision);
        }
        if self
            .previous_revision
            .is_some_and(|previous| previous >= self.revision)
        {
            return Err(EntitlementContractError::InvalidPreviousRevision);
        }
        if self
            .rollback_of_revision
            .is_some_and(|rollback_of| rollback_of == self.revision)
        {
            return Err(EntitlementContractError::InvalidRollbackRevision);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EntitlementRollbackRef {
    pub rollback_id: String,
    pub from_revision: u64,
    pub to_revision: u64,
    pub reason: String,
    pub requested_by: PrincipalRef,
    pub requested_at: DateTime<Utc>,
}

impl EntitlementRollbackRef {
    pub fn validate(&self) -> Result<(), EntitlementContractError> {
        if self.rollback_id.trim().is_empty() {
            return Err(EntitlementContractError::EmptyRollbackId);
        }
        if self.from_revision == 0
            || self.to_revision == 0
            || self.from_revision == self.to_revision
        {
            return Err(EntitlementContractError::InvalidRollbackRevision);
        }
        if self.reason.trim().is_empty() {
            return Err(EntitlementContractError::EmptyRollbackReason);
        }
        self.requested_by
            .validate()
            .map_err(|_| EntitlementContractError::InvalidPrincipal)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(tag = "subject_type", rename_all = "snake_case")]
pub enum EntitlementSubject {
    Principal {
        principal: PrincipalRef,
    },
    Organization {
        organization_id: String,
    },
    Agent {
        organization_id: Option<String>,
        agent_id: String,
    },
}

impl EntitlementSubject {
    pub fn validate(&self) -> Result<(), EntitlementContractError> {
        match self {
            EntitlementSubject::Principal { principal } => principal
                .validate()
                .map_err(|_| EntitlementContractError::InvalidPrincipal),
            EntitlementSubject::Organization { organization_id } => validate_required_id(
                organization_id,
                EntitlementContractError::EmptyOrganizationId,
            ),
            EntitlementSubject::Agent {
                organization_id,
                agent_id,
            } => {
                if organization_id
                    .as_deref()
                    .is_some_and(|organization_id| organization_id.trim().is_empty())
                {
                    return Err(EntitlementContractError::EmptyOrganizationId);
                }
                validate_required_id(agent_id, EntitlementContractError::EmptyAgentId)
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EntitlementSummary {
    pub entitlement_id: String,
    pub subject: EntitlementSubject,
    pub product: ProductIdentifier,
    pub plan: PlanIdentifier,
    pub status: EntitlementStatus,
    pub quantity: u32,
    pub granted_by: AuditActor,
    pub granted_at: DateTime<Utc>,
    pub valid_from: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub revoke_reason: Option<String>,
    pub contract_version: EntitlementContractVersion,
    pub rollback: Option<EntitlementRollbackRef>,
}

impl EntitlementSummary {
    pub fn validate(&self) -> Result<(), EntitlementContractError> {
        validate_required_id(
            &self.entitlement_id,
            EntitlementContractError::EmptyEntitlementId,
        )?;
        self.subject.validate()?;
        self.product.validate()?;
        self.plan.validate()?;
        if self.plan.product != self.product {
            return Err(EntitlementContractError::PlanProductMismatch);
        }
        if self.quantity == 0 {
            return Err(EntitlementContractError::InvalidQuantity);
        }
        validate_time_window(self.valid_from, self.expires_at)?;
        if matches!(self.status, EntitlementStatus::Revoked) && self.revoked_at.is_none() {
            return Err(EntitlementContractError::MissingRevokedAt);
        }
        self.granted_by
            .principal
            .validate()
            .map_err(|_| EntitlementContractError::InvalidPrincipal)?;
        self.contract_version.validate()?;
        if let Some(rollback) = &self.rollback {
            rollback.validate()?;
        }
        Ok(())
    }

    pub fn effective_status_at(&self, now: DateTime<Utc>) -> EntitlementStatus {
        if self.status.is_terminal() {
            return self.status;
        }
        if has_expired(self.expires_at, now) {
            EntitlementStatus::Expired
        } else {
            self.status
        }
    }

    pub fn is_effective_at(&self, now: DateTime<Utc>) -> bool {
        matches!(
            self.effective_status_at(now),
            EntitlementStatus::Granted | EntitlementStatus::Active
        ) && now >= self.valid_from
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct GrantEntitlementRequest {
    pub subject: EntitlementSubject,
    pub product: ProductIdentifier,
    pub plan: PlanIdentifier,
    pub quantity: u32,
    pub valid_from: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub granted_by: PrincipalRef,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RevokeEntitlementRequest {
    pub entitlement_id: String,
    pub revoked_by: PrincipalRef,
    pub reason: String,
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExpireEntitlementRequest {
    pub entitlement_id: String,
    pub expired_by: PrincipalRef,
    pub expired_at: DateTime<Utc>,
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EntitlementAuditContext {
    pub audit_id: String,
    pub action: EntitlementLifecycleAction,
    pub actor: AuditActor,
    pub resource_type: String,
    pub resource_id: String,
    pub product: ProductIdentifier,
    pub plan: Option<PlanIdentifier>,
    pub request_id: Option<String>,
    pub reason: Option<String>,
    pub metadata: serde_json::Value,
    pub occurred_at: DateTime<Utc>,
    pub contract_version: EntitlementContractVersion,
}

pub fn entitlement_transition_result(
    current: EntitlementStatus,
    target: EntitlementStatus,
) -> Result<EntitlementStatus, EntitlementContractError> {
    if current.can_transition_to(target) {
        Ok(target)
    } else {
        Err(EntitlementContractError::InvalidTransition)
    }
}
