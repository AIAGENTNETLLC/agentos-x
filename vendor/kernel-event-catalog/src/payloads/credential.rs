use crate::{EventPayload, EventType};

// ── EnterpriseAgentCredentialProvisioned ──────────────────────────────────────

/// Agent 凭据签发事件。
///
/// 字段来自 `EventType::EnterpriseAgentCredentialProvisioned.code()` 对应的 outbox 写入：
/// `{ "credential": credential_summary, "actor": actor }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EnterpriseAgentCredentialProvisionedPayload {
    /// 凭据记录 ID（enterprise_agent_credentials.id）。
    pub credential_id: String,
    /// Agent 身份标识（AGIN）。
    pub agent_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 凭据类型（hmac / api_key 等）。
    pub credential_type: String,
    /// 签发时间。
    pub provisioned_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for EnterpriseAgentCredentialProvisionedPayload {
    fn event_type() -> EventType {
        EventType::EnterpriseAgentCredentialProvisioned
    }
}

// ── EnterpriseAgentCredentialRotated ─────────────────────────────────────────

/// Agent 凭据轮换事件。
///
/// 字段来自 `EventType::EnterpriseAgentCredentialRotated.code()` 对应的 outbox 写入：
/// `{ "credential": credential_summary, "actor": actor }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EnterpriseAgentCredentialRotatedPayload {
    /// 凭据记录 ID。
    pub credential_id: String,
    /// Agent 身份标识（AGIN）。
    pub agent_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 轮换时间。
    pub rotated_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for EnterpriseAgentCredentialRotatedPayload {
    fn event_type() -> EventType {
        EventType::EnterpriseAgentCredentialRotated
    }
}

// ── EnterpriseAgentCredentialRevoked ─────────────────────────────────────────

/// Agent 凭据吊销事件。
///
/// 字段来自 `EventType::EnterpriseAgentCredentialRevoked.code()` 对应的 outbox 写入：
/// `{ "credential_id": credential_id, "actor": actor }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EnterpriseAgentCredentialRevokedPayload {
    /// 凭据记录 ID。
    pub credential_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 吊销时间。
    pub revoked_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for EnterpriseAgentCredentialRevokedPayload {
    fn event_type() -> EventType {
        EventType::EnterpriseAgentCredentialRevoked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_provisioned_roundtrip() {
        let p = EnterpriseAgentCredentialProvisionedPayload {
            credential_id: "cred-1".into(),
            agent_id: "agin:org-1:agent-abc".into(),
            organization_id: "org-1".into(),
            credential_type: "hmac".into(),
            provisioned_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: EnterpriseAgentCredentialProvisionedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.credential_id, p2.credential_id);
        assert_eq!(
            EnterpriseAgentCredentialProvisionedPayload::event_type(),
            EventType::EnterpriseAgentCredentialProvisioned
        );
    }

    #[test]
    fn credential_rotated_roundtrip() {
        let p = EnterpriseAgentCredentialRotatedPayload {
            credential_id: "cred-1".into(),
            agent_id: "agin:org-1:agent-abc".into(),
            organization_id: "org-1".into(),
            rotated_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: EnterpriseAgentCredentialRotatedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.credential_id, p2.credential_id);
        assert_eq!(
            EnterpriseAgentCredentialRotatedPayload::event_type(),
            EventType::EnterpriseAgentCredentialRotated
        );
    }

    #[test]
    fn credential_revoked_roundtrip() {
        let p = EnterpriseAgentCredentialRevokedPayload {
            credential_id: "cred-1".into(),
            organization_id: "org-1".into(),
            revoked_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: EnterpriseAgentCredentialRevokedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.credential_id, p2.credential_id);
        assert_eq!(
            EnterpriseAgentCredentialRevokedPayload::event_type(),
            EventType::EnterpriseAgentCredentialRevoked
        );
    }
}
