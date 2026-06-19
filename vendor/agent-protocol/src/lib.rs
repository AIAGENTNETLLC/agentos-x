use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RealtimeEventType {
    AgentStatus,
    AgentCommand,
    FleetHealth,
    WorkspaceActivity,
    OrgEvent,
    SystemAlert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatusEventKind {
    CommandAck,
    CommandResult,
    MetricsReport,
    TaskStarted,
    TaskCompleted,
    TaskFailed,
    TaskSkipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskLifecycleStatus {
    Pending,
    InProgress,
    Completed,
    Blocked,
}

impl TaskLifecycleStatus {
    pub fn from_legacy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "pending" | "todo" => Self::Pending,
            "running" | "in_progress" | "in-progress" | "processing" => Self::InProgress,
            "done" | "completed" | "success" => Self::Completed,
            "failed" | "blocked" | "cancelled" | "error" => Self::Blocked,
            _ => Self::Pending,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskExecutionSource {
    Poll,
    Realtime,
    Websocket,
    Manual,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FleetCommand {
    pub command_id: String,
    pub command: String,
    pub payload: Value,
    pub issued_by: String,
    pub issued_at: DateTime<Utc>,
    pub timeout_ms: Option<u64>,
    pub organization_id: Option<String>,
    pub fleet_id: Option<String>,
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentTaskEnvelope {
    pub task_id: String,
    pub request_id: String,
    pub correlation_id: String,
    pub status: TaskLifecycleStatus,
    pub context: String,
    pub action: String,
    pub microtask: Option<String>,
    pub agent_hint: Option<String>,
    pub organization_id: Option<String>,
    pub fleet_id: Option<String>,
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CapabilityCallRequest {
    pub task_id: String,
    pub request_id: String,
    pub correlation_id: String,
    pub capability_id: String,
    pub input: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DecisionResolution {
    pub decision_id: String,
    pub option_id: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RealtimeEnvelope {
    pub event_type: RealtimeEventType,
    pub source: String,
    pub organization_id: Option<String>,
    pub fleet_id: Option<String>,
    pub agent_id: Option<String>,
    pub agin: Option<String>,
    pub payload: Value,
    pub emitted_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentStatusEvent {
    pub event: AgentStatusEventKind,
    pub task_id: Option<String>,
    pub command_id: Option<String>,
    pub command: Option<String>,
    pub success: Option<bool>,
    pub attempts: Option<u32>,
    pub error: Option<String>,
    pub metadata: Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_legacy_statuses() {
        assert_eq!(
            TaskLifecycleStatus::from_legacy("running"),
            TaskLifecycleStatus::InProgress
        );
        assert_eq!(
            TaskLifecycleStatus::from_legacy("done"),
            TaskLifecycleStatus::Completed
        );
        assert_eq!(
            TaskLifecycleStatus::from_legacy("failed"),
            TaskLifecycleStatus::Blocked
        );
        assert_eq!(
            TaskLifecycleStatus::from_legacy(""),
            TaskLifecycleStatus::Pending
        );
    }
}
