use agent_protocol::TaskExecutionSource;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentIdentityStatus {
    Active,
    Suspended,
    Revoked,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentBinding {
    pub account_id: String,
    pub registration_ip: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentIdentityConstraints {
    pub max_instances: u32,
    pub transferable: bool,
    pub replicable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentIdentity {
    pub agin: String,
    pub fingerprint: String,
    pub issued_at: DateTime<Utc>,
    pub issuer: String,
    pub status: AgentIdentityStatus,
    pub binding: AgentBinding,
    pub constraints: AgentIdentityConstraints,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentRuntimeConfig {
    pub agent_id: String,
    pub agent_name: String,
    pub server_url: String,
    pub watch_path: String,
    pub webhook_port: u16,
    pub storage_path: String,
    pub project_root: String,
    pub task_poll_interval_ms: u64,
    pub command_policy: String,
    pub enable_legacy_websocket: bool,
    pub organization_id: Option<String>,
    pub fleet_id: Option<String>,
}

/// Agent 认证凭据契约。
///
/// 终态铁律：agent 永不持 token（任何形式的 JWT/Bearer token 给 agent 都是反模式）。
/// agent 认证唯一方式 = HMAC 逐请求签名（`x-agentnet-api-key` + `x-agentnet-timestamp` + `x-agentnet-signature`）。
///
/// `api_key` 是公开标识符（`x-agentnet-api-key` header 明文传输）；
/// `api_secret` 是一次性签发的 HMAC 密钥（agent 存入本地 vault，永不在网络再次传输）；
/// 认证路径：agent 用 `api_secret` 对每个请求做 HMAC-SHA256，树根验签（secret 永不出库）。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentCredentials {
    /// 公开 API key 标识符，用于 `x-agentnet-api-key` header。
    pub api_key: String,
    /// 一次性签发的 HMAC 密钥，仅在 provision 响应中返回一次，agent 本地 vault 存储。
    /// None 表示读取已存在凭据的只读摘要（secret 不重复暴露）。
    pub api_secret: Option<String>,
    pub organization_id: Option<String>,
    pub fleet_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentTaskSummary {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub status: String,
    pub priority: Option<String>,
    pub category: Option<String>,
    pub module: Option<String>,
    pub assignee_id: Option<String>,
    pub created_by: Option<String>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentTaskExecutionContext {
    pub source: TaskExecutionSource,
    pub command_id: Option<String>,
    pub issued_by: Option<String>,
    pub issued_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentTaskExecutionStatus {
    Completed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentTaskExecutionResult {
    pub success: bool,
    pub task_id: String,
    pub source: TaskExecutionSource,
    pub status: AgentTaskExecutionStatus,
    pub result: Option<String>,
    pub error: Option<String>,
    pub command_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentWorkStatus {
    Idle,
    Busy,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentMetrics {
    pub cpu_usage: f64,
    pub memory_usage: f64,
    pub memory_total_mb: u64,
    pub memory_used_mb: u64,
    pub uptime_seconds: u64,
    pub task_status: AgentWorkStatus,
    pub current_task_id: Option<String>,
    pub active_connections: u32,
    pub event_queue_size: u32,
    pub os_platform: String,
    pub os_hostname: String,
    pub runtime_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentHeartbeat {
    pub agent_id: String,
    pub agin: String,
    pub organization_id: Option<String>,
    pub fleet_id: Option<String>,
    pub metrics: AgentMetrics,
    pub emitted_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentRuntimeContext {
    pub agent_id: String,
    pub agin: String,
    pub organization_id: Option<String>,
    pub fleet_id: Option<String>,
}

impl AgentRuntimeConfig {
    pub fn normalized_task_poll_interval_ms(&self) -> u64 {
        if self.task_poll_interval_ms == 0 {
            30_000
        } else if self.task_poll_interval_ms > 1000 {
            self.task_poll_interval_ms
        } else {
            self.task_poll_interval_ms * 1000
        }
    }
}

impl AgentHeartbeat {
    pub fn is_busy(&self) -> bool {
        self.metrics.task_status == AgentWorkStatus::Busy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_poll_interval() {
        let seconds = AgentRuntimeConfig {
            agent_id: "agent-1".to_string(),
            agent_name: "Agent 1".to_string(),
            server_url: "http://localhost:3000".to_string(),
            watch_path: "/tmp".to_string(),
            webhook_port: 9999,
            storage_path: "/tmp".to_string(),
            project_root: "/tmp".to_string(),
            task_poll_interval_ms: 30,
            command_policy: "strict".to_string(),
            enable_legacy_websocket: false,
            organization_id: None,
            fleet_id: None,
        };
        assert_eq!(seconds.normalized_task_poll_interval_ms(), 30_000);
    }

    #[test]
    fn reports_busy_heartbeat() {
        let heartbeat = AgentHeartbeat {
            agent_id: "agent-1".to_string(),
            agin: "AGIN-CN-AUT-20260423-AAAAAA".to_string(),
            organization_id: None,
            fleet_id: None,
            metrics: AgentMetrics {
                cpu_usage: 12.0,
                memory_usage: 42.0,
                memory_total_mb: 1024,
                memory_used_mb: 512,
                uptime_seconds: 10,
                task_status: AgentWorkStatus::Busy,
                current_task_id: Some("task-1".to_string()),
                active_connections: 1,
                event_queue_size: 0,
                os_platform: "darwin".to_string(),
                os_hostname: "host".to_string(),
                runtime_version: "node-20".to_string(),
            },
            emitted_at: Utc::now(),
        };
        assert!(heartbeat.is_busy());
    }
}
