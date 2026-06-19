use crate::{EventPayload, EventType};

// ── EnterpriseFleetCreated ────────────────────────────────────────────────────

/// 企业 Fleet 创建事件（EOS 企业维度写入）。
///
/// 字段来自 `persistence.rs` 中 `EventType::EnterpriseFleetCreated.code()` 对应的 outbox 写入：
/// `{ "fleet": fleet, "actor": actor }` —— 这里拍平取核心字段，保持轻量。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EnterpriseFleetCreatedPayload {
    /// Fleet 唯一标识。
    pub fleet_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// Fleet 名称。
    pub fleet_name: String,
    /// 初始状态（active / suspended）。
    pub status: String,
    /// 创建时间。
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for EnterpriseFleetCreatedPayload {
    fn event_type() -> EventType {
        EventType::EnterpriseFleetCreated
    }
}

// ── FleetCreated ─────────────────────────────────────────────────────────────

/// 客户 Fleet 创建事件（安装时写入 customer_fleets）。
///
/// 字段来自 `EventType::FleetCreated.code()` 对应的 outbox 写入：
/// `{ "fleet_id", "organization_id", "customer_instance_id", "fact_source", "actor" }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FleetCreatedPayload {
    /// Fleet 唯一标识。
    pub fleet_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 来源客户实例 ID。
    pub customer_instance_id: String,
    /// 写入事实来源标签（如 `"customer_enterprise_os_fleet"`）。
    pub fact_source: String,
}

impl EventPayload for FleetCreatedPayload {
    fn event_type() -> EventType {
        EventType::FleetCreated
    }
}

// ── NodeRegistered ────────────────────────────────────────────────────────────

/// 节点注册成功事件（节点在 Fleet 下完成首次注册）。
///
/// 字段来自 `EventType::NodeRegistered.code()` 对应的 outbox 写入：
/// `{ "node_id", "fleet_id", "organization_id", "runtime_agent_id", "host_fingerprint_hash", "event_kind" }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NodeRegisteredPayload {
    /// 节点 ID（customer_nodes.node_id）。
    pub node_id: String,
    /// 所属 Fleet。
    pub fleet_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 对应的 Runtime Agent 记录 ID。
    pub runtime_agent_id: String,
    /// 节点主机指纹哈希（防指纹替换）。
    pub host_fingerprint_hash: String,
}

impl EventPayload for NodeRegisteredPayload {
    fn event_type() -> EventType {
        EventType::NodeRegistered
    }
}

// ── EnterpriseFleetAgentAdded ─────────────────────────────────────────────────

/// Agent 加入企业 Fleet 事件（enterprise_fleet_agents 写入后发出）。
///
/// 字段来自 `"enterprise.fleet.agent_added"` 对应的 outbox 写入：
/// `{ "fleet_agent": fleet_agent_item, "actor": actor }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EnterpriseFleetAgentAddedPayload {
    /// fleet_agent 记录 ID（enterprise_fleet_agents.id）。
    pub fleet_agent_id: String,
    /// 所属 Fleet。
    pub fleet_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 加入的 Agent ID（AGIN）。
    pub agent_id: String,
    /// 在 Fleet 中的角色（coordinator / worker / observer）。
    pub role: String,
    /// 加入时间。
    pub added_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for EnterpriseFleetAgentAddedPayload {
    fn event_type() -> EventType {
        EventType::EnterpriseFleetAgentAdded
    }
}

// ── NodeHealthReported ────────────────────────────────────────────────────────

/// 节点健康上报事件（指纹异常路径；正常路径用 FleetNodeHealthReported）。
///
/// 字段来自 `"node.health_reported"` 对应的 outbox 写入：
/// `{ "node_id", "fleet_id", "organization_id", "status", "health", "error_code", ... }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NodeHealthReportedPayload {
    /// 节点 ID。
    pub node_id: String,
    /// 所属 Fleet。
    pub fleet_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 节点状态（blocked / active）。
    pub status: String,
    /// 健康状态（healthy / unhealthy / degraded）。
    pub health: String,
    /// 错误码（可选，如 "host_fingerprint_changed"）。
    #[serde(default)]
    pub error_code: Option<String>,
}

impl EventPayload for NodeHealthReportedPayload {
    fn event_type() -> EventType {
        EventType::NodeHealthReported
    }
}

// ── FleetNodeHealthReportedPayload（原有）────────────────────────────────────

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FleetNodeHealthReportedPayload {
    pub fleet_id: String,
    pub node_id: String,
    pub health_status: String,
    pub reported_at: chrono::DateTime<chrono::Utc>,
    pub metrics: serde_json::Value,
}

impl EventPayload for FleetNodeHealthReportedPayload {
    fn event_type() -> EventType {
        EventType::FleetNodeHealthReported
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fleet_node_health_reported_roundtrip() {
        let p = FleetNodeHealthReportedPayload {
            fleet_id: "fleet-1".into(),
            node_id: "node-1".into(),
            health_status: "healthy".into(),
            reported_at: chrono::Utc::now(),
            metrics: serde_json::json!({"mem_pct": 42}),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: FleetNodeHealthReportedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.health_status, p2.health_status);
        assert_eq!(
            FleetNodeHealthReportedPayload::event_type(),
            EventType::FleetNodeHealthReported
        );
    }

    #[test]
    fn enterprise_fleet_agent_added_roundtrip() {
        let p = EnterpriseFleetAgentAddedPayload {
            fleet_agent_id: "fa-1".into(),
            fleet_id: "fleet-1".into(),
            organization_id: "org-1".into(),
            agent_id: "agin:org-1:agent-abc".into(),
            role: "worker".into(),
            added_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: EnterpriseFleetAgentAddedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.role, p2.role);
        assert_eq!(
            EnterpriseFleetAgentAddedPayload::event_type(),
            EventType::EnterpriseFleetAgentAdded
        );
    }

    #[test]
    fn node_health_reported_roundtrip() {
        let p = NodeHealthReportedPayload {
            node_id: "node-1".into(),
            fleet_id: "fleet-1".into(),
            organization_id: "org-1".into(),
            status: "blocked".into(),
            health: "unhealthy".into(),
            error_code: Some("host_fingerprint_changed".into()),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: NodeHealthReportedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.error_code, p2.error_code);
        assert_eq!(
            NodeHealthReportedPayload::event_type(),
            EventType::NodeHealthReported
        );
    }

    #[test]
    fn enterprise_fleet_created_roundtrip() {
        let p = EnterpriseFleetCreatedPayload {
            fleet_id: "fleet-ent-1".into(),
            organization_id: "org-1".into(),
            fleet_name: "Production Fleet".into(),
            status: "active".into(),
            created_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: EnterpriseFleetCreatedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.fleet_id, p2.fleet_id);
        assert_eq!(
            EnterpriseFleetCreatedPayload::event_type(),
            EventType::EnterpriseFleetCreated
        );
    }

    #[test]
    fn fleet_created_roundtrip() {
        let p = FleetCreatedPayload {
            fleet_id: "cfleet-1".into(),
            organization_id: "org-1".into(),
            customer_instance_id: "ci-1".into(),
            fact_source: "customer_enterprise_os_fleet".into(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: FleetCreatedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.fleet_id, p2.fleet_id);
        assert_eq!(FleetCreatedPayload::event_type(), EventType::FleetCreated);
    }

    #[test]
    fn node_registered_roundtrip() {
        let p = NodeRegisteredPayload {
            node_id: "node-1".into(),
            fleet_id: "fleet-1".into(),
            organization_id: "org-1".into(),
            runtime_agent_id: "ra-1".into(),
            host_fingerprint_hash: "sha256:abc".into(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: NodeRegisteredPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.node_id, p2.node_id);
        assert_eq!(
            NodeRegisteredPayload::event_type(),
            EventType::NodeRegistered
        );
    }
}
