use chrono::{DateTime, Utc};
use kernel_contracts::{AuditActor, PrincipalRef};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::entitlement::{
    EntitlementContractVersion, EntitlementSubject, PlanIdentifier, ProductIdentifier,
};
use crate::error::{
    has_expired, validate_required_id, validate_time_window, EntitlementContractError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LicenseStatus {
    Draft,
    Issued,
    Active,
    Grace,
    Suspended,
    Revoked,
    Expired,
    Tampered,
}

impl std::fmt::Display for LicenseStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl LicenseStatus {
    /// 返回 snake_case 字符串表示（与 serde 序列化值一致）。
    pub fn as_str(self) -> &'static str {
        match self {
            LicenseStatus::Draft => "draft",
            LicenseStatus::Issued => "issued",
            LicenseStatus::Active => "active",
            LicenseStatus::Grace => "grace",
            LicenseStatus::Suspended => "suspended",
            LicenseStatus::Revoked => "revoked",
            LicenseStatus::Expired => "expired",
            LicenseStatus::Tampered => "tampered",
        }
    }

    pub fn can_transition_to(self, target: LicenseStatus) -> bool {
        use LicenseStatus::*;

        match self {
            Draft => matches!(target, Issued | Revoked),
            Issued => matches!(target, Active | Grace | Revoked | Expired | Tampered),
            Active => matches!(target, Grace | Suspended | Revoked | Expired | Tampered),
            Grace => matches!(target, Active | Revoked | Expired | Tampered),
            Suspended => matches!(target, Active | Revoked | Expired | Tampered),
            Revoked | Expired | Tampered => false,
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            LicenseStatus::Revoked | LicenseStatus::Expired | LicenseStatus::Tampered
        )
    }

    /// 将 license 状态映射到 denial code（用于权益门禁拒绝原因）。
    ///
    /// 仅终止态返回 Some：Expired/Revoked/Tampered；其他活跃态返回 None。
    pub fn denial_code(self) -> Option<LicenseDenialCode> {
        match self {
            LicenseStatus::Expired => Some(LicenseDenialCode::Expired),
            LicenseStatus::Revoked => Some(LicenseDenialCode::Revoked),
            LicenseStatus::Tampered => Some(LicenseDenialCode::TamperedPayload),
            _ => None,
        }
    }

    /// 函数式形式：基于散字段（status + expires_at + grace_until + now）计算 effective
    /// status，不需要构造完整 [`LicenseSummary`]。
    pub fn effective_at(
        self,
        expires_at: Option<chrono::DateTime<chrono::Utc>>,
        grace_until: Option<chrono::DateTime<chrono::Utc>>,
        now: chrono::DateTime<chrono::Utc>,
    ) -> LicenseStatus {
        if self.is_terminal() {
            return self;
        }
        if expires_at.is_some_and(|expires_at| now >= expires_at) {
            if grace_until.is_some_and(|grace_until| now < grace_until) {
                LicenseStatus::Grace
            } else {
                LicenseStatus::Expired
            }
        } else {
            self
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LicenseSignatureEnvelope {
    pub key_id: String,
    pub algorithm: String,
    pub payload_hash: String,
    pub signature: String,
    pub signed_at: DateTime<Utc>,
}

impl LicenseSignatureEnvelope {
    pub fn validate(&self) -> Result<(), EntitlementContractError> {
        validate_required_id(&self.key_id, EntitlementContractError::EmptyLicenseKeyId)?;
        validate_required_id(
            &self.algorithm,
            EntitlementContractError::EmptyLicenseSignatureAlgorithm,
        )?;
        validate_required_id(
            &self.payload_hash,
            EntitlementContractError::EmptyLicensePayloadHash,
        )?;
        validate_required_id(
            &self.signature,
            EntitlementContractError::EmptyLicenseSignature,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LicenseDeploymentBinding {
    pub organization_id: String,
    pub deployment_fingerprint_hash: String,
    pub activated_by: PrincipalRef,
    pub activated_at: DateTime<Utc>,
}

impl LicenseDeploymentBinding {
    pub fn validate(&self) -> Result<(), EntitlementContractError> {
        validate_required_id(
            &self.organization_id,
            EntitlementContractError::EmptyOrganizationId,
        )?;
        validate_required_id(
            &self.deployment_fingerprint_hash,
            EntitlementContractError::EmptyDeploymentFingerprintHash,
        )?;
        self.activated_by
            .validate()
            .map_err(|_| EntitlementContractError::InvalidPrincipal)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LicenseDenialCode {
    InvalidSignature,
    UnknownKey,
    Expired,
    Revoked,
    OrganizationMismatch,
    DeploymentMismatch,
    RollbackDetected,
    SeatLimitExceeded,
    MissingBinding,
    TamperedPayload,
}

impl LicenseDenialCode {
    pub fn code(self) -> &'static str {
        match self {
            LicenseDenialCode::InvalidSignature => "license.invalid_signature",
            LicenseDenialCode::UnknownKey => "license.unknown_key",
            LicenseDenialCode::Expired => "license.expired",
            LicenseDenialCode::Revoked => "license.revoked",
            LicenseDenialCode::OrganizationMismatch => "license.organization_mismatch",
            LicenseDenialCode::DeploymentMismatch => "license.deployment_mismatch",
            LicenseDenialCode::RollbackDetected => "license.rollback_detected",
            LicenseDenialCode::SeatLimitExceeded => "license.seat_limit_exceeded",
            LicenseDenialCode::MissingBinding => "license.missing_binding",
            LicenseDenialCode::TamperedPayload => "license.tampered_payload",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LicenseSeatUsage {
    pub license_id: String,
    pub organization_id: String,
    pub seat_limit: u32,
    pub active_members: u32,
    pub pending_invitations: u32,
    pub measured_at: DateTime<Utc>,
}

impl LicenseSeatUsage {
    pub fn validate(&self) -> Result<(), EntitlementContractError> {
        validate_required_id(&self.license_id, EntitlementContractError::EmptyLicenseId)?;
        validate_required_id(
            &self.organization_id,
            EntitlementContractError::EmptyOrganizationId,
        )?;
        if self.seat_limit == 0 {
            return Err(EntitlementContractError::InvalidSeatLimit);
        }
        if self.active_members.saturating_add(self.pending_invitations) > self.seat_limit {
            return Err(EntitlementContractError::SeatLimitExceeded);
        }
        Ok(())
    }

    pub fn available_seats(&self) -> u32 {
        self.seat_limit
            .saturating_sub(self.active_members.saturating_add(self.pending_invitations))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LicenseSummary {
    pub license_id: String,
    pub entitlement_id: String,
    pub license_key_hash: String,
    pub holder: EntitlementSubject,
    pub product: ProductIdentifier,
    pub plan: PlanIdentifier,
    pub status: LicenseStatus,
    pub seat_limit: Option<u32>,
    pub issued_by: AuditActor,
    pub issued_at: DateTime<Utc>,
    pub valid_from: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub grace_until: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub binding: Option<LicenseDeploymentBinding>,
    pub signature: Option<LicenseSignatureEnvelope>,
    pub last_verified_revision: Option<u64>,
    pub contract_version: EntitlementContractVersion,
}

impl LicenseSummary {
    pub fn validate(&self) -> Result<(), EntitlementContractError> {
        validate_required_id(&self.license_id, EntitlementContractError::EmptyLicenseId)?;
        validate_required_id(
            &self.entitlement_id,
            EntitlementContractError::EmptyEntitlementId,
        )?;
        validate_required_id(
            &self.license_key_hash,
            EntitlementContractError::EmptyLicenseKeyHash,
        )?;
        self.holder.validate()?;
        self.product.validate()?;
        self.plan.validate()?;
        if self.plan.product != self.product {
            return Err(EntitlementContractError::PlanProductMismatch);
        }
        validate_time_window(self.valid_from, self.expires_at)?;
        if let Some(grace_until) = self.grace_until {
            if self
                .expires_at
                .is_some_and(|expires_at| grace_until <= expires_at)
                || grace_until <= self.valid_from
            {
                return Err(EntitlementContractError::InvalidGraceWindow);
            }
        }
        if matches!(self.status, LicenseStatus::Revoked) && self.revoked_at.is_none() {
            return Err(EntitlementContractError::MissingRevokedAt);
        }
        if let Some(seat_limit) = self.seat_limit {
            if seat_limit == 0 {
                return Err(EntitlementContractError::InvalidSeatLimit);
            }
        }
        if let Some(binding) = &self.binding {
            binding.validate()?;
        }
        if let Some(signature) = &self.signature {
            signature.validate()?;
        }
        if self
            .last_verified_revision
            .is_some_and(|revision| revision > self.contract_version.revision)
        {
            return Err(EntitlementContractError::LicenseRollbackDetected);
        }
        self.issued_by
            .principal
            .validate()
            .map_err(|_| EntitlementContractError::InvalidPrincipal)?;
        self.contract_version.validate()?;
        Ok(())
    }

    pub fn effective_status_at(&self, now: DateTime<Utc>) -> LicenseStatus {
        if self.status.is_terminal() {
            return self.status;
        }
        if has_expired(self.expires_at, now) {
            if self
                .grace_until
                .is_some_and(|grace_until| now < grace_until)
            {
                LicenseStatus::Grace
            } else {
                LicenseStatus::Expired
            }
        } else {
            self.status
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct IssueLicenseRequest {
    pub entitlement_id: String,
    pub holder: EntitlementSubject,
    pub product: ProductIdentifier,
    pub plan: PlanIdentifier,
    pub seat_limit: Option<u32>,
    pub valid_from: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub grace_until: Option<DateTime<Utc>>,
    pub issued_by: PrincipalRef,
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ActivateLicenseRequest {
    pub license_id: String,
    pub signed_license: LicenseSignatureEnvelope,
    pub license_payload: serde_json::Value,
    pub organization_id: String,
    pub deployment_fingerprint_hash: String,
    pub activated_by: PrincipalRef,
    pub observed_revision: Option<u64>,
    pub activated_at: DateTime<Utc>,
}

impl ActivateLicenseRequest {
    pub fn validate(&self) -> Result<(), EntitlementContractError> {
        validate_required_id(&self.license_id, EntitlementContractError::EmptyLicenseId)?;
        self.signed_license.validate()?;
        validate_required_id(
            &self.organization_id,
            EntitlementContractError::EmptyOrganizationId,
        )?;
        validate_required_id(
            &self.deployment_fingerprint_hash,
            EntitlementContractError::EmptyDeploymentFingerprintHash,
        )?;
        self.activated_by
            .validate()
            .map_err(|_| EntitlementContractError::InvalidPrincipal)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RevokeLicenseRequest {
    pub organization_id: String,
    pub license_id: String,
    pub revoked_by: PrincipalRef,
    pub reason: Option<String>,
}

impl RevokeLicenseRequest {
    pub fn validate(&self) -> Result<(), EntitlementContractError> {
        validate_required_id(
            &self.organization_id,
            EntitlementContractError::EmptyOrganizationId,
        )?;
        validate_required_id(&self.license_id, EntitlementContractError::EmptyLicenseId)?;
        self.revoked_by
            .validate()
            .map_err(|_| EntitlementContractError::InvalidPrincipal)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LicenseActivationResult {
    pub license_id: String,
    pub organization_id: String,
    pub status: LicenseStatus,
    pub seat_limit: Option<u32>,
    pub binding: Option<LicenseDeploymentBinding>,
    pub denial: Option<LicenseDenialCode>,
    pub effective_at: DateTime<Utc>,
    pub grace_until: Option<DateTime<Utc>>,
}

impl LicenseActivationResult {
    pub fn validate(&self) -> Result<(), EntitlementContractError> {
        validate_required_id(&self.license_id, EntitlementContractError::EmptyLicenseId)?;
        validate_required_id(
            &self.organization_id,
            EntitlementContractError::EmptyOrganizationId,
        )?;
        if self.seat_limit.is_some_and(|seat_limit| seat_limit == 0) {
            return Err(EntitlementContractError::InvalidSeatLimit);
        }
        if let Some(binding) = &self.binding {
            binding.validate()?;
        }
        Ok(())
    }
}

pub fn license_transition_result(
    current: LicenseStatus,
    target: LicenseStatus,
) -> Result<LicenseStatus, EntitlementContractError> {
    if current.can_transition_to(target) {
        Ok(target)
    } else {
        Err(EntitlementContractError::InvalidTransition)
    }
}
