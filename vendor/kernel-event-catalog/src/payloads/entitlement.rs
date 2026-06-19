use crate::{EventPayload, EventType};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EntitlementActivatedPayload {
    pub account_id: String,
    pub organization_id: String,
    pub entitlement_id: String,
    pub license_id: String,
    pub plan_id: String,
    pub activated_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for EntitlementActivatedPayload {
    fn event_type() -> EventType {
        EventType::EntitlementActivated
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EntitlementRevokedPayload {
    pub entitlement_id: String,
    pub license_id: String,
    pub reason: String,
    pub revoked_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for EntitlementRevokedPayload {
    fn event_type() -> EventType {
        EventType::EntitlementRevoked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entitlement_activated_roundtrip() {
        let p = EntitlementActivatedPayload {
            account_id: "acc-1".into(),
            organization_id: "org-1".into(),
            entitlement_id: "ent-1".into(),
            license_id: "lic-1".into(),
            plan_id: "plan-pro".into(),
            activated_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: EntitlementActivatedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.entitlement_id, p2.entitlement_id);
        assert_eq!(
            EntitlementActivatedPayload::event_type(),
            EventType::EntitlementActivated
        );
    }

    #[test]
    fn entitlement_revoked_roundtrip() {
        let p = EntitlementRevokedPayload {
            entitlement_id: "ent-2".into(),
            license_id: "lic-2".into(),
            reason: "non-payment".into(),
            revoked_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: EntitlementRevokedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.reason, p2.reason);
        assert_eq!(
            EntitlementRevokedPayload::event_type(),
            EventType::EntitlementRevoked
        );
    }
}
