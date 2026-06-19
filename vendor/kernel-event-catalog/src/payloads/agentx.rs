use crate::{EventPayload, EventType};

// ── RuntimeAgentRegistered ────────────────────────────────────────────────────

/// Runtime agent 首次注册成功事件。
///
/// 字段来自 `EventType::RuntimeAgentRegistered.code()` 对应的 outbox 写入：
/// `{ "runtime_agent": runtime_agent_summary, "actor": actor }`
/// 这里提取核心定位字段，扩展信息保留在 `metadata`。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RuntimeAgentRegisteredPayload {
    /// Runtime Agent 数据库记录 ID（enterprise_runtime_agents.id）。
    pub runtime_agent_id: String,
    /// Agent 的 AGIN 身份标识。
    pub agent_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 所属 Fleet。
    pub fleet_id: Option<String>,
    /// 注册时声明的能力列表（如 ["fleet.node.bootstrap", "fleet.deployment.install"]）。
    pub capabilities: Vec<String>,
    /// 注册时间。
    pub registered_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for RuntimeAgentRegisteredPayload {
    fn event_type() -> EventType {
        EventType::RuntimeAgentRegistered
    }
}

// ── RuntimeAgentOnline ────────────────────────────────────────────────────────

/// Runtime agent 心跳 / 上线事件。
///
/// 字段来自 `EventType::RuntimeAgentOnline.code()` 对应的 outbox 写入：
/// `{ "runtime_agent": runtime_agent_summary, "actor": actor }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RuntimeAgentOnlinePayload {
    /// Runtime Agent 数据库记录 ID。
    pub runtime_agent_id: String,
    /// Agent 的 AGIN 身份标识。
    pub agent_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 所属 Fleet。
    pub fleet_id: Option<String>,
    /// 当前状态（online / idle / busy）。
    pub status: String,
    /// 最后心跳时间。
    pub last_seen_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AgentxRegisteredPayload {
    pub agentx_id: String,
    pub customer_instance_id: String,
    pub runtime_profile: String,
    pub host_fingerprint: String,
    pub registered_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for AgentxRegisteredPayload {
    fn event_type() -> EventType {
        EventType::AgentxRegistered
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AgentxHeartbeatPayload {
    pub agentx_id: String,
    pub status: String,
    pub last_seen_at: chrono::DateTime<chrono::Utc>,
    pub metrics: serde_json::Value,
}

impl EventPayload for AgentxHeartbeatPayload {
    fn event_type() -> EventType {
        EventType::AgentxHeartbeat
    }
}

impl EventPayload for RuntimeAgentOnlinePayload {
    fn event_type() -> EventType {
        EventType::RuntimeAgentOnline
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_agent_registered_roundtrip() {
        let p = RuntimeAgentRegisteredPayload {
            runtime_agent_id: "ra-1".into(),
            agent_id: "agin:org-1:agent-abc".into(),
            organization_id: "org-1".into(),
            fleet_id: Some("fleet-1".into()),
            capabilities: vec!["fleet.node.bootstrap".into()],
            registered_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: RuntimeAgentRegisteredPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.agent_id, p2.agent_id);
        assert_eq!(
            RuntimeAgentRegisteredPayload::event_type(),
            EventType::RuntimeAgentRegistered
        );
    }

    #[test]
    fn runtime_agent_online_roundtrip() {
        let p = RuntimeAgentOnlinePayload {
            runtime_agent_id: "ra-1".into(),
            agent_id: "agin:org-1:agent-abc".into(),
            organization_id: "org-1".into(),
            fleet_id: Some("fleet-1".into()),
            status: "online".into(),
            last_seen_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: RuntimeAgentOnlinePayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.status, p2.status);
        assert_eq!(
            RuntimeAgentOnlinePayload::event_type(),
            EventType::RuntimeAgentOnline
        );
    }

    #[test]
    fn agentx_registered_roundtrip() {
        let p = AgentxRegisteredPayload {
            agentx_id: "ax-1".into(),
            customer_instance_id: "ci-1".into(),
            runtime_profile: "l3-full".into(),
            host_fingerprint: "sha256:abc".into(),
            registered_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: AgentxRegisteredPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.runtime_profile, p2.runtime_profile);
        assert_eq!(
            AgentxRegisteredPayload::event_type(),
            EventType::AgentxRegistered
        );
    }

    #[test]
    fn agentx_heartbeat_roundtrip() {
        let p = AgentxHeartbeatPayload {
            agentx_id: "ax-1".into(),
            status: "running".into(),
            last_seen_at: chrono::Utc::now(),
            metrics: serde_json::json!({"cpu": 0.5}),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: AgentxHeartbeatPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.status, p2.status);
        assert_eq!(
            AgentxHeartbeatPayload::event_type(),
            EventType::AgentxHeartbeat
        );
    }
}
