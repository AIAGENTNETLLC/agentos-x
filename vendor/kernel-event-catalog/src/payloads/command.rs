use crate::{EventPayload, EventType};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CommandDispatchedPayload {
    pub command_id: String,
    pub customer_instance_id: String,
    pub command_type: String,
    pub dispatched_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for CommandDispatchedPayload {
    fn event_type() -> EventType {
        EventType::CommandDispatched
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExecutionReceiptedPayload {
    pub command_id: String,
    pub status: String,
    pub receipt_payload: serde_json::Value,
    pub receipted_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for ExecutionReceiptedPayload {
    fn event_type() -> EventType {
        EventType::ExecutionReceipted
    }
}

// ── FleetCommandIssued ────────────────────────────────────────────────────────

/// Fleet 命令下发事件（fleet_command 写入后广播给 fleet 内所有 agent）。
///
/// 字段来自 `"fleet.command.issued"` 对应的 outbox 写入：
/// `{ "command": fleet_command_summary, "actor": actor }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FleetCommandIssuedPayload {
    /// Fleet 命令记录 ID（enterprise_fleet_commands.id）。
    pub command_id: String,
    /// 所属 Fleet。
    pub fleet_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 命令类型（如 "capability.invoke"、"fleet.deployment.install"）。
    pub command_type: String,
    /// 目标 agent 列表（空表示广播给所有 fleet agent）。
    #[serde(default)]
    pub target_agent_ids: Vec<String>,
    /// 下发时间。
    pub issued_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for FleetCommandIssuedPayload {
    fn event_type() -> EventType {
        EventType::FleetCommandIssued
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_dispatched_roundtrip() {
        let p = CommandDispatchedPayload {
            command_id: "cmd-1".into(),
            customer_instance_id: "ci-1".into(),
            command_type: "shell.exec".into(),
            dispatched_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: CommandDispatchedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.command_type, p2.command_type);
        assert_eq!(
            CommandDispatchedPayload::event_type(),
            EventType::CommandDispatched
        );
    }

    #[test]
    fn fleet_command_issued_roundtrip() {
        let p = FleetCommandIssuedPayload {
            command_id: "fcmd-1".into(),
            fleet_id: "fleet-1".into(),
            organization_id: "org-1".into(),
            command_type: "fleet.deployment.install".into(),
            target_agent_ids: vec!["agent-a".into()],
            issued_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: FleetCommandIssuedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.command_type, p2.command_type);
        assert_eq!(
            FleetCommandIssuedPayload::event_type(),
            EventType::FleetCommandIssued
        );
    }

    #[test]
    fn execution_receipted_roundtrip() {
        let p = ExecutionReceiptedPayload {
            command_id: "cmd-1".into(),
            status: "success".into(),
            receipt_payload: serde_json::json!({"exit_code": 0}),
            receipted_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: ExecutionReceiptedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.status, p2.status);
        assert_eq!(
            ExecutionReceiptedPayload::event_type(),
            EventType::ExecutionReceipted
        );
    }
}
