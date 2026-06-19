//! kernel-license · 跨产品 license / entitlement / delivery token 契约内核
//!
//! 本 crate 承载 AgentNet 平台 License / Entitlement / Delivery 三个领域的稳定 DTO、
//! 状态机和验证语义。所有产品（企业OS / IM / ECC / AgentX）必须通过本 crate 消费
//! 这些类型，不允许各自重复定义。
//!
//! ## 模块边界
//!
//! - [`entitlement`]: 权益、产品/计划标识、订阅主体、生命周期动作
//! - [`license`]: License 状态机、签名 envelope、部署绑定、激活/吊销请求与结果
//! - [`delivery`]: Delivery Token 状态机、handshake 请求/响应、binding 状态
//! - [`error`]: [`EntitlementContractError`] 跨模块共享错误枚举

pub mod delivery;
pub mod entitlement;
pub mod error;
pub mod license;
pub mod verify;

pub use delivery::*;
pub use entitlement::*;
pub use error::EntitlementContractError;
pub use license::*;
pub use verify::{
    license_payload_bool, license_payload_string, verify_license_ed25519_signature,
    verify_license_hmac_signature, verify_license_signature, LicenseSigningKeys, ALGORITHM_ED25519,
    ALGORITHM_HMAC_SHA256,
};

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone, Utc};
    use kernel_contracts::{AuditActor, PrincipalRef, PrincipalType, SellableProductLine};

    fn sample_principal() -> PrincipalRef {
        PrincipalRef {
            principal_type: PrincipalType::Human,
            principal_id: "user_001".to_string(),
        }
    }

    fn sample_audit_actor() -> AuditActor {
        AuditActor::from_principal(sample_principal())
    }

    fn sample_product() -> ProductIdentifier {
        ProductIdentifier::new(SellableProductLine::EnterpriseOs, "enterprise_os")
    }

    fn sample_plan() -> PlanIdentifier {
        PlanIdentifier::new(sample_product(), "team")
    }

    fn sample_contract_version() -> EntitlementContractVersion {
        EntitlementContractVersion::new("v1", 1)
    }

    #[test]
    fn entitlement_status_transitions() {
        assert!(EntitlementStatus::Requested.can_transition_to(EntitlementStatus::Granted));
        assert!(EntitlementStatus::Granted.can_transition_to(EntitlementStatus::Active));
        assert!(EntitlementStatus::Active.can_transition_to(EntitlementStatus::Revoked));
        assert!(!EntitlementStatus::Revoked.can_transition_to(EntitlementStatus::Active));
        assert!(EntitlementStatus::Revoked.is_terminal());
        assert!(EntitlementStatus::Expired.is_terminal());
    }

    #[test]
    fn license_status_transitions() {
        assert!(LicenseStatus::Draft.can_transition_to(LicenseStatus::Issued));
        assert!(LicenseStatus::Issued.can_transition_to(LicenseStatus::Active));
        assert!(LicenseStatus::Active.can_transition_to(LicenseStatus::Grace));
        assert!(LicenseStatus::Grace.can_transition_to(LicenseStatus::Active));
        assert!(!LicenseStatus::Revoked.can_transition_to(LicenseStatus::Active));
        assert!(LicenseStatus::Tampered.is_terminal());
    }

    #[test]
    fn delivery_token_status_transitions() {
        assert!(DeliveryTokenStatus::Issued.can_transition_to(DeliveryTokenStatus::Redeemed));
        assert!(DeliveryTokenStatus::Redeemed.can_transition_to(DeliveryTokenStatus::Revoked));
        assert!(!DeliveryTokenStatus::Revoked.can_transition_to(DeliveryTokenStatus::Issued));
        assert_eq!(
            delivery_token_transition_result(
                DeliveryTokenStatus::Issued,
                DeliveryTokenStatus::Redeemed
            ),
            Ok(DeliveryTokenStatus::Redeemed)
        );
        assert_eq!(
            delivery_token_transition_result(
                DeliveryTokenStatus::Revoked,
                DeliveryTokenStatus::Issued
            ),
            Err(EntitlementContractError::InvalidTransition)
        );
    }

    #[test]
    fn entitlement_summary_validate_success() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        let summary = EntitlementSummary {
            entitlement_id: "ent_001".to_string(),
            subject: EntitlementSubject::Organization {
                organization_id: "org_001".to_string(),
            },
            product: sample_product(),
            plan: sample_plan(),
            status: EntitlementStatus::Active,
            quantity: 5,
            granted_by: sample_audit_actor(),
            granted_at: now,
            valid_from: now,
            expires_at: Some(now + Duration::days(30)),
            revoked_at: None,
            revoke_reason: None,
            contract_version: sample_contract_version(),
            rollback: None,
        };
        assert!(summary.validate().is_ok());
        assert_eq!(
            summary.effective_status_at(now + Duration::days(15)),
            EntitlementStatus::Active
        );
        assert_eq!(
            summary.effective_status_at(now + Duration::days(31)),
            EntitlementStatus::Expired
        );
    }

    #[test]
    fn license_seat_usage_validate() {
        let usage = LicenseSeatUsage {
            license_id: "lic_001".to_string(),
            organization_id: "org_001".to_string(),
            seat_limit: 10,
            active_members: 3,
            pending_invitations: 2,
            measured_at: Utc::now(),
        };
        assert!(usage.validate().is_ok());
        assert_eq!(usage.available_seats(), 5);

        let bad = LicenseSeatUsage {
            seat_limit: 4,
            active_members: 3,
            pending_invitations: 2,
            ..usage
        };
        assert_eq!(
            bad.validate(),
            Err(EntitlementContractError::SeatLimitExceeded)
        );
    }

    #[test]
    fn license_signature_envelope_validate() {
        let envelope = LicenseSignatureEnvelope {
            key_id: "k1".to_string(),
            algorithm: "ed25519".to_string(),
            payload_hash: "deadbeef".to_string(),
            signature: "abcd".to_string(),
            signed_at: Utc::now(),
        };
        assert!(envelope.validate().is_ok());

        let bad = LicenseSignatureEnvelope {
            key_id: " ".to_string(),
            ..envelope
        };
        assert_eq!(
            bad.validate(),
            Err(EntitlementContractError::EmptyLicenseKeyId)
        );
    }

    #[test]
    fn error_codes_and_messages_round_trip() {
        let err = EntitlementContractError::SeatLimitExceeded;
        assert_eq!(err.code(), "entitlement.seat_limit_exceeded");
        assert!(err.message().contains("seat limit"));
    }

    #[test]
    fn license_status_denial_code_maps_terminal() {
        assert_eq!(
            LicenseStatus::Expired.denial_code(),
            Some(LicenseDenialCode::Expired)
        );
        assert_eq!(
            LicenseStatus::Revoked.denial_code(),
            Some(LicenseDenialCode::Revoked)
        );
        assert_eq!(
            LicenseStatus::Tampered.denial_code(),
            Some(LicenseDenialCode::TamperedPayload)
        );
        assert_eq!(LicenseStatus::Active.denial_code(), None);
        assert_eq!(LicenseStatus::Grace.denial_code(), None);
    }

    #[test]
    fn license_status_effective_at_function_form() {
        let now = Utc.with_ymd_and_hms(2026, 5, 1, 0, 0, 0).unwrap();
        let later = now + Duration::days(10);
        let after_grace = now + Duration::days(20);
        let expires = now + Duration::days(5);
        let grace = now + Duration::days(15);

        // 未过期：保持原状态
        assert_eq!(
            LicenseStatus::Active.effective_at(Some(expires), Some(grace), now),
            LicenseStatus::Active
        );
        // 过期但在 grace 内：变 Grace
        assert_eq!(
            LicenseStatus::Active.effective_at(Some(expires), Some(grace), later),
            LicenseStatus::Grace
        );
        // 超过 grace：变 Expired
        assert_eq!(
            LicenseStatus::Active.effective_at(Some(expires), Some(grace), after_grace),
            LicenseStatus::Expired
        );
        // 终止态保持
        assert_eq!(
            LicenseStatus::Revoked.effective_at(Some(expires), Some(grace), later),
            LicenseStatus::Revoked
        );
    }

    #[test]
    fn status_display_matches_serde_snake_case() {
        // EntitlementStatus
        assert_eq!(EntitlementStatus::Active.to_string(), "active");
        assert_eq!(EntitlementStatus::Requested.to_string(), "requested");
        assert_eq!(
            serde_json::to_value(EntitlementStatus::Active).unwrap(),
            serde_json::json!("active")
        );

        // LicenseStatus
        assert_eq!(LicenseStatus::Active.to_string(), "active");
        assert_eq!(LicenseStatus::Tampered.to_string(), "tampered");
        assert_eq!(
            serde_json::to_value(LicenseStatus::Grace).unwrap(),
            serde_json::json!("grace")
        );

        // DeliveryTokenStatus
        assert_eq!(DeliveryTokenStatus::Issued.to_string(), "issued");
        assert_eq!(DeliveryTokenStatus::Redeemed.to_string(), "redeemed");
    }

    #[test]
    fn product_identifier_validate() {
        let p = sample_product();
        assert!(p.validate().is_ok());

        let bad = ProductIdentifier {
            product_code: "  ".to_string(),
            ..sample_product()
        };
        assert_eq!(
            bad.validate(),
            Err(EntitlementContractError::EmptyProductCode)
        );
    }
}
