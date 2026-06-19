use crate::{EventPayload, EventType};

/// `org.member.added` 事件载荷 — human principal 加入组织后发布到脊柱。
///
/// EOS 侧业务写入成员关系后发布此事件；树根 reconcile 消费并幂等写入
/// `org_human_memberships` binding 表。
///
/// 向后兼容：`display_name` / `added_by` 为 Option，旧生产者无需携带。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OrgMemberAddedPayload {
    /// 组织 principal_id，格式 `org:<uuid>`
    pub org_no: String,
    /// 加入的人类 principal_id，格式 `human:<uuid>`
    pub human_id: String,
    /// 事件发生时间（EOS 侧业务写入时间）
    pub occurred_at: chrono::DateTime<chrono::Utc>,
    /// 可选：操作人 principal_id（human 或 agent）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added_by: Option<String>,
}

impl EventPayload for OrgMemberAddedPayload {
    fn event_type() -> EventType {
        EventType::OrgMemberAdded
    }
}

/// `org.member.removed` 事件载荷 — human principal 从组织移除后发布到脊柱。
///
/// 树根 reconcile 消费并幂等软删除（status = 'removed'）binding 记录。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OrgMemberRemovedPayload {
    /// 组织 principal_id，格式 `org:<uuid>`
    pub org_no: String,
    /// 移除的人类 principal_id，格式 `human:<uuid>`
    pub human_id: String,
    /// 事件发生时间
    pub occurred_at: chrono::DateTime<chrono::Utc>,
    /// 可选：操作人 principal_id
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed_by: Option<String>,
}

impl EventPayload for OrgMemberRemovedPayload {
    fn event_type() -> EventType {
        EventType::OrgMemberRemoved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_added_roundtrip() {
        let p = OrgMemberAddedPayload {
            org_no: "org:00000000-0000-0000-0000-000000000001".into(),
            human_id: "human:00000000-0000-0000-0000-000000000002".into(),
            occurred_at: chrono::Utc::now(),
            added_by: Some("human:00000000-0000-0000-0000-000000000003".into()),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: OrgMemberAddedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.org_no, p2.org_no);
        assert_eq!(p.human_id, p2.human_id);
        assert_eq!(
            OrgMemberAddedPayload::event_type(),
            EventType::OrgMemberAdded
        );
    }

    #[test]
    fn member_removed_roundtrip() {
        let p = OrgMemberRemovedPayload {
            org_no: "org:00000000-0000-0000-0000-000000000001".into(),
            human_id: "human:00000000-0000-0000-0000-000000000002".into(),
            occurred_at: chrono::Utc::now(),
            removed_by: None,
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: OrgMemberRemovedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.org_no, p2.org_no);
        assert_eq!(
            OrgMemberRemovedPayload::event_type(),
            EventType::OrgMemberRemoved
        );
    }

    #[test]
    fn added_payload_missing_optional_fields_ok() {
        let json = r#"{
            "org_no": "org:00000000-0000-0000-0000-000000000001",
            "human_id": "human:00000000-0000-0000-0000-000000000002",
            "occurred_at": "2026-01-01T00:00:00Z"
        }"#;
        let p: OrgMemberAddedPayload = serde_json::from_str(json).unwrap();
        assert!(p.added_by.is_none());
    }
}
