use crate::{EventPayload, EventType};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CustomerInstanceActivatedPayload {
    pub customer_instance_id: String,
    pub organization_id: String,
    pub license_id: String,
    pub activated_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for CustomerInstanceActivatedPayload {
    fn event_type() -> EventType {
        EventType::CustomerInstanceActivated
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CustomerInstanceHeartbeatPayload {
    pub customer_instance_id: String,
    pub health: String,
    pub version: String,
    pub last_seen_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for CustomerInstanceHeartbeatPayload {
    fn event_type() -> EventType {
        EventType::CustomerInstanceHeartbeat
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn customer_instance_activated_roundtrip() {
        let p = CustomerInstanceActivatedPayload {
            customer_instance_id: "ci-1".into(),
            organization_id: "org-1".into(),
            license_id: "lic-1".into(),
            activated_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: CustomerInstanceActivatedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.customer_instance_id, p2.customer_instance_id);
        assert_eq!(
            CustomerInstanceActivatedPayload::event_type(),
            EventType::CustomerInstanceActivated
        );
    }

    #[test]
    fn customer_instance_heartbeat_roundtrip() {
        let p = CustomerInstanceHeartbeatPayload {
            customer_instance_id: "ci-1".into(),
            health: "healthy".into(),
            version: "1.0.0".into(),
            last_seen_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: CustomerInstanceHeartbeatPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.health, p2.health);
        assert_eq!(
            CustomerInstanceHeartbeatPayload::event_type(),
            EventType::CustomerInstanceHeartbeat
        );
    }
}
