//! root-eos-contracts · Root EnterpriseOS 跨产品契约内核
//!
//! 本 crate 提供 Root EnterpriseOS 的稳定 DTO 集合。Root EOS 是 AgentNet 自有的
//! 「事实源」服务，承载账户 / 组织 / 权益 / License / Seat / 客户实例注册 /
//! 激活会话 / OAuth Client / 凭据 / 审计证据等主事实。
//!
//! 当前阶段（Phase A2）只抽取 schema/DTO；业务实现（HTTP routes / service fn /
//! sqlx repository）仍保留在企业OS control-plane，由 persistence.rs 通过
//! `pub use root_eos_contracts::*` 重导出保持向后兼容。
//!
//! Relay（Customer EOS ↔ Root 命令通道）部分的 DTO 因依赖 agent-sync 类型，
//! Phase A2 暂不抽取，留在企业OS persistence.rs。
//!
//! ## 模块边界
//!
//! - [`account`]：Account / Organization 主事实
//! - [`entitlement`]：Entitlement / License / Seat + Lifecycle Refresh
//! - [`activation`]：Customer Instance / Activation Session + Token 签发 / 激活 / 吊销
//! - [`deployment`]：Deployment Authorization · 部署授权 token
//! - [`credential`]：OAuth Client / Credential Ref + 轮换
//! - [`audit`]：Audit Evidence Row + Query
//! - [`facts`]：批量 FactsUpsert / Snapshot / MutationResult
//! - [`decision`]：AuthorizedDownloadDecision
//! - [`error`]：[`RootEosError`]

pub mod account;
pub mod activation;
pub mod audit;
pub mod credential;
pub mod decision;
pub mod deployment;
pub mod entitlement;
pub mod error;
pub mod facts;

pub use account::*;
pub use activation::*;
pub use audit::*;
pub use credential::*;
pub use decision::*;
pub use deployment::*;
pub use entitlement::*;
pub use error::RootEosError;
pub use facts::*;

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use kernel_contracts::{PrincipalRef, PrincipalType};
    use serde_json::json;

    fn sample_principal() -> PrincipalRef {
        PrincipalRef::new("ops_001", PrincipalType::Human)
    }

    #[test]
    fn account_row_serde_roundtrip() {
        let row = RootCommercialAccountRow {
            account_id: "acc_001".into(),
            email: "owner@example.com".into(),
            status: "active".into(),
            plan_id: "per_seat".into(),
            source_product: "WEBSITE".into(),
            metadata: json!({}),
            created_at: Some(Utc::now()),
            updated_at: Some(Utc::now()),
        };
        let s = serde_json::to_string(&row).unwrap();
        let parsed: RootCommercialAccountRow = serde_json::from_str(&s).unwrap();
        assert_eq!(parsed.account_id, "acc_001");
        assert_eq!(parsed.email, "owner@example.com");
    }

    #[test]
    fn activation_token_response_holds_session_and_instance() {
        let now = Utc::now();
        let session = RootActivationSessionRow {
            activation_session_id: "as_001".into(),
            customer_instance_id: Some("ci_001".into()),
            license_id: Some("lic_001".into()),
            organization_id: "org_001".into(),
            status: "issued".into(),
            activation_token_hash: Some("deadbeef".into()),
            expires_at: Some(now),
            activated_at: None,
            actor_principal_id: Some("ops_001".into()),
            actor_principal_type: Some("human".into()),
            metadata: json!({}),
            created_at: Some(now),
            updated_at: Some(now),
        };
        let instance = RootCustomerInstanceRow {
            customer_instance_id: "ci_001".into(),
            organization_id: "org_001".into(),
            license_id: Some("lic_001".into()),
            deployment_id: None,
            instance_id: None,
            status: "pending".into(),
            health: "unknown".into(),
            region: None,
            endpoint_ref: None,
            metadata: json!({}),
            created_at: Some(now),
            updated_at: Some(now),
        };
        let resp = RootCustomerActivationTokenIssueResponse {
            activation_session: session,
            customer_instance: instance,
            activation_token: "act_xxx".into(),
            evidence_ref: "evi_001".into(),
            expires_at: now,
        };
        assert_eq!(resp.activation_token, "act_xxx");
    }

    #[test]
    fn deployment_authorization_request_validates_payload_shape() {
        let req = RootDeploymentAuthorizationIssueRequest {
            organization_id: "org_001".into(),
            license_id: "lic_001".into(),
            customer_instance_id: Some("ci_001".into()),
            scope: Some(json!({"actions": ["install", "upgrade"]})),
            ttl_seconds: Some(600),
            idempotency_key: Some("idem_xyz".into()),
            recorded_by: sample_principal(),
        };
        let s = serde_json::to_string(&req).unwrap();
        assert!(s.contains("\"organization_id\":\"org_001\""));
        assert!(s.contains("\"license_id\":\"lic_001\""));
    }

    #[test]
    fn facts_upsert_default_empty_collections() {
        let upsert = serde_json::from_str::<RootCommercialFactsUpsert>(
            r#"{
                "account": {"account_id":"acc","email":"a@b","status":"active",
                            "plan_id":"free","source_product":"WEBSITE","metadata":{}},
                "recorded_by": {"principal_id":"u_1","principal_type":"human"}
            }"#,
        )
        .unwrap();
        assert!(upsert.entitlements.is_empty());
        assert!(upsert.licenses.is_empty());
        assert!(upsert.seats.is_empty());
    }

    #[test]
    fn audit_evidence_query_defaults_all_optional() {
        let q = RootAuditEvidenceQuery::default();
        assert!(q.organization_id.is_none());
        assert!(q.resource_type.is_none());
        assert!(q.limit.is_none());
    }

    #[test]
    fn error_codes_are_stable() {
        assert_eq!(
            RootEosError::EmptyAccountId.code(),
            "root_eos.empty_account_id"
        );
        assert_eq!(
            RootEosError::InvalidTtlSeconds.code(),
            "root_eos.invalid_ttl_seconds"
        );
    }

    #[test]
    fn authorized_download_decision_carries_evidence_refs() {
        let now = Utc::now();
        let dec = RootAuthorizedDownloadDecision {
            allowed: true,
            reason: "license_active".into(),
            account_id: "acc_001".into(),
            product_line: "ENTERPRISE_OS".into(),
            artifact_kind: Some("installer".into()),
            entitlement: None,
            license: None,
            customer_instances: vec![],
            evidence_refs: vec![],
            decided_at: now,
        };
        assert!(dec.allowed);
        assert_eq!(dec.product_line, "ENTERPRISE_OS");
    }
}
