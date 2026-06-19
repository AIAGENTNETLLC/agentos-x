use crate::{EventPayload, EventType};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AuditEvidenceCreatedPayload {
    pub evidence_id: String,
    pub evidence_kind: String,
    pub actor_principal: String,
    pub occurred_at: chrono::DateTime<chrono::Utc>,
    pub ref_path: String,
}

impl EventPayload for AuditEvidenceCreatedPayload {
    fn event_type() -> EventType {
        EventType::AuditEvidenceCreated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_evidence_created_roundtrip() {
        let p = AuditEvidenceCreatedPayload {
            evidence_id: "ev-1".into(),
            evidence_kind: "command.receipt".into(),
            actor_principal: "agent:ax-1".into(),
            occurred_at: chrono::Utc::now(),
            ref_path: "delivery/ev-1.json".into(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: AuditEvidenceCreatedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.evidence_kind, p2.evidence_kind);
        assert_eq!(
            AuditEvidenceCreatedPayload::event_type(),
            EventType::AuditEvidenceCreated
        );
    }
}
