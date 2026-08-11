use crate::capability::{CapabilityBootstrap, ExecutionStatus, SkillRunReceipt, SkillRunRequest};
use crate::command::{
    Command as RuntimeCommand, CommandManager, CommandResult, CommandType,
};
use crate::config::{CommandPolicy, LlmConfig, RuntimeMode};
use crate::conversation::{
    ActionRisk, AgentXConversationInput, AgentXConversationModelOutput, ConversationAutonomyEngine,
    SystemAgentXToolExecutor, assess_action_risk, operator_allows_tool,
};
use crate::evidence::{
    DeliveryEvidence, EvidenceError, EvidencePublisher, EvidenceStore, EvidenceType,
};
use agentx_soul::model_access::client::LlmChatMessage;
use agentx_soul::model_access::resilient::ResilientLlmClient;
use agentx_soul::model_access::routing::Scenario;
use crate::config::{LlmRoutingConfig, LlmRoutingSidecarExt, LlmSidecarExt};
use crate::embedding::LocalDeterministicEmbedding;
use crate::memory::{MemoryEntry, MemoryManager, MemoryRecallQuery, MemoryType};
use crate::nl_execution::NaturalLanguageExecutionKernel;
use crate::platform::{
    ControlledCommandDecision, HostAssetProfile, PlatformTask, TaskPriority,
};
// runtime_tests.rs（use super::*）依赖此名；lib 路径经各方法本地 use 引用。
#[allow(unused_imports)]
use crate::platform::ControlledCommandPolicy;
use crate::self_drive::{
    DecisionGate, FiredTrigger, LlmStatePlanner, PlanConstraints, ReasonContext, SelfDriveEngine,
    TriggerAction,
};
use crate::state_store::{run_reasoning_cycle, StateStore};
use crate::state_sync::{StateCategory, StateSyncManager};
use chrono::{DateTime, Utc};
use kernel_contracts::{NaturalLanguageRunInput, PrincipalRef, PrincipalType};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AgentRuntimeConfig {
    #[serde(default = "default_poll_interval")]
    task_poll_interval_ms: u64,
    #[serde(default = "default_webhook_port")]
    webhook_port: u16,
    #[serde(default)]
    runtime_mode: RuntimeMode,
    #[serde(default)]
    command_policy: CommandPolicy,
    #[serde(default)]
    llm: LlmConfig,
}

fn default_poll_interval() -> u64 {
    5000
}
fn default_webhook_port() -> u16 {
    3100
}

impl Default for AgentRuntimeConfig {
    fn default() -> Self {
        Self {
            task_poll_interval_ms: default_poll_interval(),
            webhook_port: default_webhook_port(),
            runtime_mode: RuntimeMode::Standalone,
            command_policy: CommandPolicy::Strict,
            llm: LlmConfig::default(),
        }
    }
}

impl AgentRuntimeConfig {
    fn with_runtime_env_overrides(mut self) -> Self {
        if let Some(value) = env_u64("AGENTX_TASK_POLL_INTERVAL_MS") {
            self.task_poll_interval_ms = value;
        }
        if let Some(value) = env_u16("AGENTX_WEBHOOK_PORT") {
            self.webhook_port = value;
        }
        if let Some(value) = env_runtime_mode("AGENTX_RUNTIME_MODE") {
            self.runtime_mode = value;
        }
        if let Some(value) = env_command_policy("AX_AUTH_STATUS") {
            self.command_policy = value;
        }
        // AGENTX_LLM_PROVIDER は旧 provider 文字列。LlmEndpoint に provider フィールドはない。
        // llm.json sidecar が唯一事実源のためここは no-op（env var は llm.json 経由で設定する）。
        let _ = env_string("AGENTX_LLM_PROVIDER"); // consumed, ignored
        if let Some(value) = env_string("AGENTX_LLM_MODEL") {
            self.llm.model = value;
        }
        if let Some(value) = env_string("AGENTX_LLM_BASE_URL") {
            self.llm.base_url = value;
        }
        if let Some(value) = env_string("AGENTX_LLM_API_KEY_REF") {
            self.llm.api_key = value;
        }
        if let Some(value) = env_u32("AGENTX_LLM_MAX_TOKENS") {
            self.llm.max_tokens = Some(value);
        }
        self
    }

    fn apply_operator_policy_to_process_env(&self) {
        if matches!(self.command_policy, CommandPolicy::Autonomous) {
            std::env::set_var("AX_AUTH_STATUS", "autonomous");
        }
    }
}

fn env_string(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// T2-4：删厂商具名白名单，改成校验 provider_id 能被映射到合法协议三值之一。
/// 合法协议：`openai_chat`（兼容 OpenAI Chat API 的所有厂商）、`openai_responses`、`anthropic`。
/// provider_id_to_protocol_label 负责实际映射；任何它能映射的值都被接受。
/// 厂商具名白名单（deepseek / minimax / moonshot / kimi / dashscope…）不再用于内核校验。
fn agentx_llm_provider_supported(provider: &str) -> bool {
    // provider_id_to_protocol_label 默认回退到 "openai_chat"，
    // 因此只要 provider 非空（前面调用方已校验非空），就映射到合法协议，判断合法。
    // 三值显式枚举为文档化目的；协议三值是内核唯一校验轴。
    matches!(
        provider_id_to_protocol_label(provider),
        "openai_chat" | "openai_responses" | "anthropic"
    )
}

/// task payload の provider_id 文字列 → LlmEndpoint.protocol の wire 値（snake_case）。
/// agent.config.json 書き込み時に使用。
fn provider_id_to_protocol_label(provider: &str) -> &'static str {
    match provider.trim().to_ascii_lowercase().as_str() {
        "anthropic" | "anthropic_messages" | "anthropic_compatible" | "custom_anthropic_compatible" => {
            "anthropic"
        }
        "openai_responses" => "openai_responses",
        _ => "openai_chat",
    }
}

fn agentx_llm_base_url_allowed(value: &str) -> bool {
    let value = value.trim();
    value.starts_with("https://")
        || value.starts_with("http://127.0.0.1")
        || value.starts_with("http://localhost")
}

fn env_u64(key: &str) -> Option<u64> {
    env_string(key).and_then(|value| value.parse::<u64>().ok())
}

fn env_u32(key: &str) -> Option<u32> {
    env_string(key).and_then(|value| value.parse::<u32>().ok())
}

fn env_u16(key: &str) -> Option<u16> {
    env_string(key).and_then(|value| value.parse::<u16>().ok())
}

fn env_runtime_mode(key: &str) -> Option<RuntimeMode> {
    match env_string(key)?.as_str() {
        "standalone" => Some(RuntimeMode::Standalone),
        "platform_connected" => Some(RuntimeMode::PlatformConnected),
        "hybrid" => Some(RuntimeMode::Hybrid),
        _ => None,
    }
}

fn env_command_policy(key: &str) -> Option<CommandPolicy> {
    match env_string(key)?.as_str() {
        "autonomous" => Some(CommandPolicy::Autonomous),
        "strict" => Some(CommandPolicy::Strict),
        "confirm_first" => Some(CommandPolicy::ConfirmFirst),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum HealthStatus {
    Healthy,
    Degraded,
    Unhealthy,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct HealthCheck {
    pub name: String,
    pub status: HealthStatus,
    pub message: String,
    pub latency_ms: Option<u64>,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct HealthReport {
    pub agin: String,
    pub overall_status: HealthStatus,
    pub checks: Vec<HealthCheck>,
    pub uptime_seconds: Option<u64>,
    pub reported_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct NetworkEndpoint {
    pub label: String,
    pub url: String,
    pub timeout_ms: u64,
    pub expected_status: u16,
}

impl NetworkEndpoint {
    pub fn new(label: &str, url: &str) -> Self {
        Self {
            label: label.to_string(),
            url: url.to_string(),
            timeout_ms: 5000,
            expected_status: 200,
        }
    }

    pub fn with_timeout(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = timeout_ms;
        self
    }

    pub fn with_expected_status(mut self, status: u16) -> Self {
        self.expected_status = status;
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct NetworkProbeResult {
    pub endpoint_label: String,
    pub url: String,
    pub reachable: bool,
    pub status_code: Option<u16>,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
    pub dns_resolved: bool,
    pub tls_ok: Option<bool>,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct NetworkHealthReport {
    pub overall_status: HealthStatus,
    pub probes: Vec<NetworkProbeResult>,
    pub dns_resolution_ok: bool,
    pub internet_reachable: bool,
    pub platform_reachable: bool,
    pub avg_latency_ms: Option<u64>,
    pub packet_loss_percent: Option<f64>,
    pub recommendations: Vec<String>,
    pub checked_at: DateTime<Utc>,
}

pub struct NetworkHealthChecker {
    endpoints: Vec<NetworkEndpoint>,
    probe: std::sync::Arc<dyn agentx_mechanism::net_probe::NetworkProbe>,
}

impl NetworkHealthChecker {
    pub fn new() -> Self {
        let endpoints = vec![
            NetworkEndpoint::new("internet", "https://www.google.com"),
            NetworkEndpoint::new("dns", "https://dns.google/resolve?name=example.com"),
        ];

        Self {
            endpoints,
            probe: std::sync::Arc::new(agentx_mechanism::net_probe::ReqwestNetworkProbe::new()),
        }
    }

    pub fn with_endpoints(mut self, endpoints: Vec<NetworkEndpoint>) -> Self {
        self.endpoints = endpoints;
        self
    }

    pub fn add_endpoint(&mut self, endpoint: NetworkEndpoint) {
        self.endpoints.push(endpoint);
    }

    pub fn add_platform_endpoint(&mut self, base_url: &str) {
        let health_url = format!("{}/health", base_url.trim_end_matches('/'));
        self.endpoints
            .push(NetworkEndpoint::new("platform", &health_url));
    }

    pub async fn probe_endpoint(&self, endpoint: &NetworkEndpoint) -> NetworkProbeResult {
        let outcome = self
            .probe
            .probe(&endpoint.url, endpoint.timeout_ms, endpoint.expected_status)
            .await;
        NetworkProbeResult {
            endpoint_label: endpoint.label.clone(),
            url: endpoint.url.clone(),
            reachable: outcome.reachable,
            status_code: outcome.status_code,
            latency_ms: outcome.latency_ms,
            error: outcome.error,
            dns_resolved: outcome.dns_resolved,
            tls_ok: outcome.tls_ok,
            checked_at: Utc::now(),
        }
    }

    pub fn probe_endpoint_sync(&self, endpoint: &NetworkEndpoint) -> NetworkProbeResult {
        let outcome = self
            .probe
            .probe_blocking(&endpoint.url, endpoint.timeout_ms, endpoint.expected_status);
        NetworkProbeResult {
            endpoint_label: endpoint.label.clone(),
            url: endpoint.url.clone(),
            reachable: outcome.reachable,
            status_code: outcome.status_code,
            latency_ms: outcome.latency_ms,
            error: outcome.error,
            dns_resolved: outcome.dns_resolved,
            tls_ok: outcome.tls_ok,
            checked_at: Utc::now(),
        }
    }

    pub async fn run_checks(&self) -> NetworkHealthReport {
        let mut probes = Vec::new();

        for endpoint in &self.endpoints {
            let result = self.probe_endpoint(endpoint).await;
            probes.push(result);
        }

        let dns_resolution_ok = probes.iter().all(|p| p.dns_resolved);
        let internet_reachable = probes
            .iter()
            .find(|p| p.endpoint_label == "internet")
            .map(|p| p.reachable)
            .unwrap_or(false);
        let platform_probe_configured = probes.iter().any(|p| p.endpoint_label == "platform");
        let platform_reachable = probes
            .iter()
            .find(|p| p.endpoint_label == "platform")
            .map(|p| p.reachable)
            .unwrap_or(false);

        let reachable_count = probes.iter().filter(|p| p.reachable).count();
        let total_count = probes.len();

        let avg_latency_ms = if reachable_count > 0 {
            let total: u64 = probes
                .iter()
                .filter(|p| p.reachable && p.latency_ms.is_some())
                .map(|p| p.latency_ms.unwrap())
                .sum();
            let count = probes
                .iter()
                .filter(|p| p.reachable && p.latency_ms.is_some())
                .count() as u64;
            if count > 0 {
                Some(total / count)
            } else {
                None
            }
        } else {
            None
        };

        let packet_loss_percent = if total_count > 0 {
            Some(((total_count - reachable_count) as f64 / total_count as f64) * 100.0)
        } else {
            None
        };

        let overall_status = if reachable_count == total_count {
            HealthStatus::Healthy
        } else if reachable_count > 0 {
            HealthStatus::Degraded
        } else {
            HealthStatus::Unhealthy
        };

        let mut recommendations = Vec::new();
        if !dns_resolution_ok {
            recommendations.push("DNS resolution failing. Check DNS configuration.".to_string());
        }
        if !internet_reachable {
            recommendations.push("Internet unreachable. Check network connectivity.".to_string());
        }
        if !platform_probe_configured {
            recommendations.push("Platform health endpoint is not configured.".to_string());
        } else if !platform_reachable {
            recommendations.push(
                "Platform unreachable. Check platform URL and firewall settings.".to_string(),
            );
        }
        if let Some(avg) = avg_latency_ms {
            if avg > 2000 {
                recommendations.push(format!(
                    "High average latency ({}ms). Consider using a closer endpoint.",
                    avg
                ));
            }
        }
        if let Some(loss) = packet_loss_percent {
            if loss > 0.0 {
                recommendations.push(format!(
                    "Packet loss detected ({:.1}%). Network may be unstable.",
                    loss
                ));
            }
        }

        NetworkHealthReport {
            overall_status,
            probes,
            dns_resolution_ok,
            internet_reachable,
            platform_reachable,
            avg_latency_ms,
            packet_loss_percent,
            recommendations,
            checked_at: Utc::now(),
        }
    }

    pub fn run_checks_sync(&self) -> NetworkHealthReport {
        let mut probes = Vec::new();

        for endpoint in &self.endpoints {
            let result = self.probe_endpoint_sync(endpoint);
            probes.push(result);
        }

        let dns_resolution_ok = probes.iter().all(|p| p.dns_resolved);
        let internet_reachable = probes
            .iter()
            .find(|p| p.endpoint_label == "internet")
            .map(|p| p.reachable)
            .unwrap_or(false);
        let platform_probe_configured = probes.iter().any(|p| p.endpoint_label == "platform");
        let platform_reachable = probes
            .iter()
            .find(|p| p.endpoint_label == "platform")
            .map(|p| p.reachable)
            .unwrap_or(false);

        let reachable_count = probes.iter().filter(|p| p.reachable).count();
        let total_count = probes.len();

        let avg_latency_ms = if reachable_count > 0 {
            let total: u64 = probes
                .iter()
                .filter(|p| p.reachable && p.latency_ms.is_some())
                .map(|p| p.latency_ms.unwrap())
                .sum();
            let count = probes
                .iter()
                .filter(|p| p.reachable && p.latency_ms.is_some())
                .count() as u64;
            if count > 0 {
                Some(total / count)
            } else {
                None
            }
        } else {
            None
        };

        let packet_loss_percent = if total_count > 0 {
            Some(((total_count - reachable_count) as f64 / total_count as f64) * 100.0)
        } else {
            None
        };

        let overall_status = if reachable_count == total_count {
            HealthStatus::Healthy
        } else if reachable_count > 0 {
            HealthStatus::Degraded
        } else {
            HealthStatus::Unhealthy
        };

        let mut recommendations = Vec::new();
        if !dns_resolution_ok {
            recommendations.push("DNS resolution failing. Check DNS configuration.".to_string());
        }
        if !internet_reachable {
            recommendations.push("Internet unreachable. Check network connectivity.".to_string());
        }
        if !platform_probe_configured {
            recommendations.push("Platform health endpoint is not configured.".to_string());
        } else if !platform_reachable {
            recommendations.push(
                "Platform unreachable. Check platform URL and firewall settings.".to_string(),
            );
        }
        if let Some(avg) = avg_latency_ms {
            if avg > 2000 {
                recommendations.push(format!(
                    "High average latency ({}ms). Consider using a closer endpoint.",
                    avg
                ));
            }
        }
        if let Some(loss) = packet_loss_percent {
            if loss > 0.0 {
                recommendations.push(format!(
                    "Packet loss detected ({:.1}%). Network may be unstable.",
                    loss
                ));
            }
        }

        NetworkHealthReport {
            overall_status,
            probes,
            dns_resolution_ok,
            internet_reachable,
            platform_reachable,
            avg_latency_ms,
            packet_loss_percent,
            recommendations,
            checked_at: Utc::now(),
        }
    }
}

impl Default for NetworkHealthChecker {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct HeartbeatPayload {
    pub agin: String,
    pub instance_id: String,
    pub status: ShellStatus,
    pub uptime_seconds: u64,
    pub task_count: u32,
    pub memory_usage_bytes: Option<u64>,
    pub last_task_at: Option<DateTime<Utc>>,
    pub sent_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeProcessSnapshot {
    pub pid: Option<u32>,
    pub alive: bool,
    pub started_at: Option<DateTime<Utc>>,
    pub uptime_seconds: Option<u64>,
    pub restart_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeStatusEvidence {
    pub agin: String,
    pub instance_id: String,
    pub version: String,
    pub shell_status: ShellStatus,
    pub health_status: HealthStatus,
    pub process: RuntimeProcessSnapshot,
    pub last_heartbeat_at: Option<DateTime<Utc>>,
    pub observed_at: DateTime<Utc>,
    pub checks: Vec<HealthCheck>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShellStatus {
    Idle,
    Busy,
    Starting,
    Stopping,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DoctorGate {
    Identity,
    Config,
    Storage,
    Network,
    Runtime,
    Registration,
    CredentialSecurity,
    SystemIntegration,
    UpgradeRollbackEvidence,
    PackageManifest,
    RuntimeHeartbeat,
    SafetyDecision,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DoctorBlocker {
    pub gate: DoctorGate,
    pub message: String,
    pub remediation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DoctorReport {
    pub agin: String,
    pub version: String,
    pub overall_status: HealthStatus,
    pub identity_ok: bool,
    pub config_ok: bool,
    pub storage_ok: bool,
    pub network_ok: bool,
    pub runtime_ok: bool,
    pub registration_ok: bool,
    pub credential_security_ok: bool,
    pub system_integration_ok: bool,
    pub upgrade_rollback_evidence_ok: bool,
    pub package_manifest_ok: bool,
    pub runtime_heartbeat_ok: bool,
    pub safety_decision_ok: bool,
    pub pre_sale_ready: bool,
    pub blockers: Vec<DoctorBlocker>,
    pub issues: Vec<String>,
    pub recommendations: Vec<String>,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProcessGuard {
    pub pid: u32,
    pub started_at: DateTime<Utc>,
    pub restart_count: u32,
    pub max_restarts: u32,
    pub restart_policy: RestartPolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RestartPolicy {
    Never,
    OnFailure,
    Always,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self::OnFailure
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("health check failed: {0}")]
    HealthCheckFailed(String),
    #[error("process not running")]
    NotRunning,
    #[error("process already running: pid {0}")]
    AlreadyRunning(u32),
    #[error("restart limit exceeded: {0}/{1}")]
    RestartLimitExceeded(u32, u32),
    #[error("heartbeat failed: {0}")]
    HeartbeatFailed(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}

/// Product 侧 ManifestArtifactVerifier 实现：碰 fs 的制品二进制校验。
/// soul gate 通过 `agentx_soul::gates::ManifestArtifactVerifier` trait 调用。
pub(crate) struct ProductManifestVerifier {
    state_store: std::sync::Arc<dyn agentx_mechanism::state_store::RuntimeStateStore>,
}

impl ProductManifestVerifier {
    pub(crate) fn new(
        state_store: std::sync::Arc<dyn agentx_mechanism::state_store::RuntimeStateStore>,
    ) -> Self {
        Self { state_store }
    }
}

impl agentx_soul::gates::ManifestArtifactVerifier for ProductManifestVerifier {
    fn release_transparency(
        &self,
        manifest: &agentx_soul::lifecycle::ReleaseManifest,
        rel_artifact_root: &std::path::Path,
    ) -> agentx_soul::lifecycle::ManifestTransparencyReport {
        let abs = if rel_artifact_root == std::path::Path::new(".") {
            self.state_store.resolve(std::path::Path::new("."))
        } else {
            self.state_store.resolve(rel_artifact_root)
        };
        crate::manifest::release_transparency_report_with_root(manifest, Some(abs.as_path()))
    }

    fn validate_host_guardian(
        &self,
        manifest: &agentx_soul::lifecycle::HostGuardianPackageManifest,
    ) -> Result<(), String> {
        crate::manifest::validate_host_guardian_current(manifest)
    }

    fn evidence_checksum_valid(&self, raw_json: &str) -> bool {
        // DeliveryEvidence::checksum_valid 是纯 sha2 自洽校验（类型在 product）；解析失败即不可信。
        serde_json::from_str::<crate::evidence::DeliveryEvidence>(raw_json)
            .map(|evidence| evidence.checksum_valid())
            .unwrap_or(false)
    }
}

// ─── T0p2：guarded 模式 GUI 批准闭环 ─────────────────────────────────────────
//
// 默认（单用户 OS·机主信任直执）模式下高风险工具直接执行，不弹批准（行为不变）。
// guarded 模式（机主切回审批）下，reply_once 遇到高风险工具：
//   ① 首遍（无批准决定）→ 不执行，把"待批准动作"经 `ReplyOutcome.pending_approval` 暴露给 GUI；
//   ② GUI 渲染批准卡片，机主点【批准】→ 再次进 reply_once_ex 携 `ApprovalDecision::Approve`，
//      仅当工具名 + 参数与当初挂起的那一个完全一致时才真执行（防错批/防替换）；
//   ③ 机主点【拒绝】→ `ApprovalDecision::Reject`，回灌拒绝结果给模型继续对话，绝不执行。
//
// 🔴 安全不变量：guarded 模式高风险工具「批准才执行；拒绝绝不执行；执行的必须是当初挂起的那一个」。

/// guarded 模式下挂起的待批准高风险动作（暴露给 GUI 渲染批准卡片）。
#[derive(Debug, Clone, PartialEq)]
pub struct PendingApproval {
    /// 工具名（如 `service.restart` / `shell.exec`）。
    pub tool: String,
    /// 参数摘要（脱敏·供卡片展示·非完整参数）。
    pub summary: String,
    /// 完整参数（脱敏前原值·批准时用于「执行的必须是当初那一个」精确比对）。
    pub args: serde_json::Value,
}

/// reply_once 的结构化结果：回复文本 + 可选待批准动作。
#[derive(Debug, Clone, PartialEq)]
pub struct ReplyOutcome {
    /// 给用户的最终中文回复文本。
    pub text: String,
    /// guarded 模式下挂起、等待 GUI 批准的高风险动作（None = 无挂起，正常回复）。
    pub pending_approval: Option<PendingApproval>,
}

/// 机主对挂起高风险动作的批准决定（reply_once_ex 注入）。
#[derive(Debug, Clone, PartialEq)]
pub enum ApprovalDecision {
    /// 首遍：无批准决定（遇高风险即挂起返回 pending_approval）。
    None,
    /// 机主批准：仅当工具名 + 参数与挂起的那一个完全一致时才执行。
    Approve { tool: String, args: serde_json::Value },
    /// 机主拒绝：回灌拒绝结果给模型，绝不执行。
    Reject { tool: String },
}

/// guarded 模式下高风险工具单次调用的处置计划（纯函数·可单测）。
///
/// 安全不变量集中在此一处判定，loop 仅消费其结果：
///   - `operator_allows`（信任直执）== true → 直接执行（默认 OS 模式·不弹批准）。
///   - guarded + `Approve` 且 tool/args 与本 call 完全一致 → 执行（批准放行那一个）。
///   - guarded + `Approve` 但 tool/args 不一致 → 不执行（防错批/防替换）。
///   - guarded + `Reject` 且 tool 匹配 → 拒绝（绝不执行）。
///   - guarded + `None`（首遍）→ 挂起（暴露 pending_approval，绝不执行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HighActionPlan {
    /// 真执行该高风险动作。
    Execute,
    /// 挂起为待批准（首遍·暴露给 GUI）。
    Pend,
    /// 拒绝（机主拒绝过的工具）。
    Reject,
    /// 已收到批准但与本 call 不匹配 → 不执行（继续，等其它 call / 下一轮）。
    SkipMismatched,
}

/// 纯判定：guarded 高风险动作的处置（不碰 IO·便于单测覆盖批准/拒绝/直执三态）。
pub(crate) fn plan_high_action(
    operator_allows: bool,
    decision: &ApprovalDecision,
    call_name: &str,
    call_args: &serde_json::Value,
) -> HighActionPlan {
    // 信任直执（默认单用户 OS 机主）→ 直接执行，guarded 闭环不介入。
    if operator_allows {
        return HighActionPlan::Execute;
    }
    match decision {
        ApprovalDecision::None => HighActionPlan::Pend,
        ApprovalDecision::Reject { tool } => {
            if tool == call_name {
                HighActionPlan::Reject
            } else {
                // 拒绝的是别的工具 → 本 call 仍按首遍挂起（绝不执行）。
                HighActionPlan::Pend
            }
        }
        ApprovalDecision::Approve { tool, args } => {
            // 「执行的必须是当初挂起的那一个」：工具名 + 参数都一致才放行。
            if tool == call_name && args == call_args {
                HighActionPlan::Execute
            } else {
                HighActionPlan::SkipMismatched
            }
        }
    }
}

pub struct RuntimeShell {
    storage_path: PathBuf,
    process_guard: Option<ProcessGuard>,
    started_at: Option<DateTime<Utc>>,
    llm_clients: std::sync::Mutex<
        std::collections::HashMap<Scenario, std::sync::Arc<ResilientLlmClient>>,
    >,
    /// 机制层文件存储窄口（WP-7 Slice 1）：runtime 状态/pidfile/回执/身份文件读写经此，
    /// 不直接 `std::fs`。soul 迁移后（Slice 4-5）gate/self_drive 也复用此 trait。
    state_store: std::sync::Arc<dyn agentx_mechanism::state_store::RuntimeStateStore>,
    /// 机制层进程控制窄口（WP-7 Slice 2）：进程存活检测/信号/spawn 经此，不直接 `libc`/`Command`。
    process_control: std::sync::Arc<dyn agentx_mechanism::process::ProcessControl>,
    /// B1/A-4 协调底座：FleetRoster = 本机职能 agent 名册（FunctionalAgentRoster）+ 跨机 peer 路由。
    /// daemon 持有 `Arc<FleetRoster>`：本机 intra-daemon 路由经 `with_local(|r| …)`·
    /// ForgeScheduler 复用同一 Arc 做跨机派单。空名册=单 agent 旧行为不变·由
    /// `roster/functional_agents.json` 配置驱动建团队。
    fleet_roster: std::sync::Arc<crate::fleet_roster::FleetRoster>,
    /// B3/B4 胜任链路：能力注册表（builtin + MCP + 产品能力统一登记·职能 agent 检索消费）。
    capability_registry: std::sync::Mutex<crate::capability_registry::CapabilityRegistry>,
    /// B5/L3 状态监控：近窗执行轨迹环形 buffer（自驱每轮 cycle 推入·detect_anomalies 检测行为异常）。
    /// 有界 [`MONITOR_TRACE_WINDOW`]·空=无历史不误判·跨周期累积让 self_monitor 真接主循环。
    recent_traces: std::sync::Mutex<std::collections::VecDeque<crate::learning_loop::ExecutionTrace>>,
    /// B5 复合 Skill 引擎：从成功执行自动提取的可复用技能库（draft·skill_id=动作序列哈希 dedup）。
    /// 启动从 `skills/extracted_skills.json` 加载·每次成功提取后 persist·跨周期/重启累积。
    skill_store: std::sync::Mutex<agent_skill::SkillStore>,
    /// A-5：Forge V2 客户端（forge_task_command/inbox_list/task_query 三工具的真调底座）。
    /// daemon 启动时构造（base_url = `FORGE_API_BASE_URL` 或默认 `http://127.0.0.1:18120`·
    /// actor = daemon agin）·所有 tool_executor 实例复用同一 Arc。None = forge-api 未配置·
    /// 三 forge_* 工具降级返回 "forge-api unavailable"。
    forge_client: Option<std::sync::Arc<crate::forge_v2_client::ForgeV2Client>>,
    /// A-4：Forge 主动调度器（缺口 2 闭合）。daemon 主循环每拍调 `scheduler.tick().await`·
    /// 拉本机 inbox → 按职能路由 → 派给本机/跨机职能 agent → 回写 Discuss 评论留 evidence。
    /// 复用 `forge_client` 的 Arc + `fleet_roster` 的 Arc 构造。None = forge-api 未配置·
    /// 主循环跳过调度 tick（不阻塞·不 panic）。
    forge_scheduler: Option<std::sync::Arc<crate::forge_scheduler::ForgeScheduler>>,
    /// D-12：自驱风险预算/审查门槛的**跨周期**状态。每轮 self_monitor 检出的异常经
    /// `SuggestedAction` 映射回此 constraints（降预算/升 L5/封 step），下一轮 `run_self_drive_reasoning`
    /// 读此值与基线（max_ops + forbidden_fields）合并成 effective constraints·闭环风险预防。
    /// 基线字段（max_ops/forbidden_fields）每轮由代码重设·不被异常放松；异常只收紧 risk_budget/
    /// require_l5_review/blocked_steps（单调收紧·不自动放松·重启回默认）。
    active_constraints: std::sync::Mutex<PlanConstraints>,
}

/// 自我监控近窗 buffer 容量（保留最近 N 条自驱执行轨迹做异常检测）。
const MONITOR_TRACE_WINDOW: usize = 20;

/// LLM 配置落盘戳（2026-08-06 热加载检测）：llm.json / llm_routing.json /
/// llm_oauth_tokens_*.json 的最大 mtime（UNIX millis）。文件不存在/目录不可读按 0，不 panic。
fn llm_config_disk_stamp(home: &std::path::Path) -> u64 {
    let mut max_ms = 0u64;
    let mut mtime_ms = |p: &std::path::Path| {
        if let Ok(md) = std::fs::metadata(p) {
            if let Ok(mt) = md.modified() {
                let ms = mt
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                max_ms = max_ms.max(ms);
            }
        }
    };
    mtime_ms(&home.join("llm.json"));
    mtime_ms(&home.join("llm_routing.json"));
    if let Ok(rd) = std::fs::read_dir(home) {
        for entry in rd.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s.starts_with("llm_oauth_tokens_") && s.ends_with(".json") {
                mtime_ms(&entry.path());
            }
        }
    }
    max_ms
}

impl RuntimeShell {
    pub fn new(storage_path: PathBuf) -> Self {
        let state_store = std::sync::Arc::new(
            agentx_mechanism::state_store::LocalFsStateStore::new(storage_path.clone()),
        );
        let process_control =
            std::sync::Arc::new(agentx_mechanism::process::LinuxProcessControl::new());
        // FR-GOL-004/005: tools share kernel_goals.json with schedule gate.
        let goals_path = storage_path.join("kernel_goals.json");
        crate::kernel::set_goals_path(&goals_path);
        Self {
            storage_path,
            process_guard: None,
            started_at: None,
            llm_clients: std::sync::Mutex::new(std::collections::HashMap::new()),
            state_store,
            process_control,
            fleet_roster: std::sync::Arc::new(crate::fleet_roster::FleetRoster::new(
                crate::functional_agent::FunctionalAgentRoster::new(),
            )),
            capability_registry: std::sync::Mutex::new(
                crate::capability_registry::CapabilityRegistry::new(),
            ),
            recent_traces: std::sync::Mutex::new(std::collections::VecDeque::new()),
            skill_store: std::sync::Mutex::new(agent_skill::SkillStore::new()),
            forge_client: None,
            forge_scheduler: None,
            // D-12：跨周期风险约束状态·启动从默认（risk_budget=High·不强制 L5·无封锁 step）开始；
            // self_monitor 异常每轮单调收紧·重启回默认（不持久化·避免陈旧封锁永久卡死）。
            active_constraints: std::sync::Mutex::new(PlanConstraints::default()),
        }
    }

    /// B5 复合 Skill 引擎：daemon 启动从盘加载已提取技能（跨重启累积）。返回加载数。
    pub fn load_skill_store(&self) -> usize {
        let rel = std::path::Path::new("skills/extracted_skills.json");
        let json = match self.state_store.read_to_string(rel) {
            Some(s) => s,
            None => return 0,
        };
        let skills: Vec<agent_skill::SkillEntity> = match serde_json::from_str(&json) {
            Ok(v) => v,
            Err(_) => return 0, // 损坏的技能库不崩 daemon·从零起
        };
        let mut n = 0usize;
        {
            let mut store = self.skill_store.lock().unwrap();
            for skill in &skills {
                store.create_skill(skill.clone());
                n += 1;
            }
        }
        // B5：加载的技能同步登记进可检索能力注册表（职能 agent 可发现自学技能）。
        for skill in &skills {
            self.register_skill_as_capability(skill);
        }
        n
    }

    /// D-6 两 store 合一：pg 优先 read-through 加载技能·pg 空/不可用回退 json。
    ///
    /// 流程：
    /// 1. 试连 pg（DATABASE_URL/AX_DATABASE_URL）·不可用→回退 [`load_skill_store`](json-only)
    /// 2. pg 有数据 → 从 pg 加载全部 SkillEntity（entity_json 反序列化）·populate store + registry
    /// 3. pg 空 → 从 json 加载 + 回填 pg（用 LocalDeterministicEmbedding 生成占位 embedding·
    ///    D-2 OnnxEmbeddingProvider 就绪后由 upsert 路径替换为真语义向量）
    ///
    /// 返回加载数。pg 不可用/空/json 损坏均不崩 daemon·降级为 json-only 或空库。
    pub async fn load_skill_store_with_pg(&self) -> usize {
        let db_url = std::env::var("DATABASE_URL")
            .ok()
            .or_else(|| std::env::var("AX_DATABASE_URL").ok());
        let Some(url) = db_url else {
            // pg 未配置 → json-only fallback（旧行为）。
            return self.load_skill_store();
        };
        let backend = match crate::pg_embedded::PgMemoryBackend::connect_external(&url).await {
            Ok(b) => b,
            Err(e) => {
                tracing::debug!("[skill] pg 不可用·回退 json: {e}");
                return self.load_skill_store();
            }
        };
        // 确保 schema 就绪（含 skill_embeddings 表·D-1/D-6）。
        if let Err(e) = backend
            .ensure_schema(crate::embedding::DEFAULT_EMBEDDING_DIM)
            .await
        {
            tracing::warn!("[skill] pg schema init 失败·回退 json: {e}");
            return self.load_skill_store();
        }
        // pg 有数据？
        let pg_count = match backend.count_skills().await {
            Ok(n) => n,
            Err(e) => {
                tracing::warn!("[skill] pg count_skills 失败·回退 json: {e}");
                return self.load_skill_store();
            }
        };
        if pg_count > 0 {
            // pg 有数据 → 从 pg 加载。
            let rows = match backend.load_all_skills_raw().await {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!("[skill] pg load_all_skills 失败·回退 json: {e}");
                    return self.load_skill_store();
                }
            };
            let mut n = 0usize;
            for (_skill_id, entity_json, _function) in &rows {
                if let Ok(skill) = serde_json::from_str::<agent_skill::SkillEntity>(entity_json) {
                    let mut store = self.skill_store.lock().unwrap();
                    store.create_skill(skill.clone());
                    drop(store);
                    self.register_skill_as_capability(&skill);
                    n += 1;
                }
            }
            tracing::info!("[skill] D-6 pg read-through 加载 {n} 条技能（pg_count={pg_count}）");
            return n;
        }
        // pg 空 → 从 json 加载 + 回填 pg。
        let json_loaded = self.load_skill_store();
        if json_loaded == 0 {
            return 0; // json 也空 → 空库
        }
        // 回填 pg：用 LocalDeterministicEmbedding 生成占位 embedding。
        let embedder = crate::embedding::LocalDeterministicEmbedding::default();
        let skills_snapshot = {
            let store = self.skill_store.lock().unwrap();
            store.search_skills("", None, None)
        };
        let mut backfilled = 0usize;
        for skill in &skills_snapshot {
            // embedding 输入 = name + description（让相似技能有相近向量）。
            let embed_input = format!("{} {}", skill.name, skill.description);
            let embedding = match crate::embedding::EmbeddingProvider::embed(&embedder, &embed_input) {
                Ok(v) => v,
                Err(_) => continue, // 单条失败不阻塞
            };
            let entity_json = match serde_json::to_string(skill) {
                Ok(s) => s,
                Err(_) => continue,
            };
            let function = crate::capability_registry::infer_functions_from_name(&skill.name)
                .into_iter()
                .next()
                .map(|f| format!("{f:?}"));
            if let Err(e) = backend
                .upsert_skill(
                    &skill.skill_id,
                    &embedding,
                    function.as_deref(),
                    &entity_json,
                )
                .await
            {
                tracing::warn!("[skill] D-6 回填 pg 失败 skill_id={}: {e}", skill.skill_id);
            } else {
                backfilled += 1;
            }
        }
        tracing::info!(
            "[skill] D-6 pg 空·从 json 加载 {json_loaded} 条 + 回填 pg {backfilled} 条"
        );
        json_loaded
    }

    /// B5：把一条复合技能登记进可检索能力注册表（source=Skill·闭合「学习→技能→可发现」）。
    /// C-3：按技能名推断适用职能（无匹配→通用·所有职能可见）。
    fn register_skill_as_capability(&self, skill: &agent_skill::SkillEntity) {
        let functions = crate::capability_registry::infer_functions_from_name(&skill.name);
        let desc = crate::capability_registry::skill_to_capability(
            &skill.skill_id,
            &skill.name,
            &skill.description,
            &skill.index.trigger_keywords,
            &functions,
        );
        self.capability_registry.lock().unwrap().register(desc);
    }

    /// B5 复合 Skill 引擎：从一条执行轨迹尝试提取可复用技能并入库 + persist。
    ///
    /// 仅干净成功且 ≥2 步的轨迹产出技能（`extract_skill_from_trace`）·skill_id=动作序列哈希
    /// → 同序列稳定同 id（dedup/复用累计）。返回提取到的 skill_id（None=本轮无可提取技能）。
    pub fn extract_and_store_skill(
        &self,
        trace: &crate::learning_loop::ExecutionTrace,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Option<String> {
        let skill = crate::learning_loop::extract_skill_from_trace(trace, now)?;
        let skill_id = skill.skill_id.clone();
        // 登记进可检索能力注册表（职能 agent 可发现自学技能·闭合学习→技能→可发现）。
        self.register_skill_as_capability(&skill);
        let snapshot = {
            let mut store = self.skill_store.lock().unwrap();
            store.create_skill(skill);
            store.search_skills("", None, None) // 全量快照（持久化用）
        };
        // persist 到盘（失败如实告警不崩·技能丢失不影响 daemon）。
        if let Ok(json) = serde_json::to_vec(&snapshot) {
            if let Err(e) = self
                .state_store
                .write(std::path::Path::new("skills/extracted_skills.json"), &json)
            {
                tracing::warn!("[skill] 提取技能 persist 失败: {e}");
            }
        }
        Some(skill_id)
    }

    /// 当前已提取技能数（evidence/自知用）。
    pub fn skill_count(&self) -> usize {
        self.skill_store
            .lock()
            .unwrap()
            .search_skills("", None, None)
            .len()
    }

    /// 召回上限：注入自驱规划 prompt 的「学过的技能」最多几条（防 prompt 爆长）。
    const SKILL_RECALL_TOP_N: usize = 3;
    /// D-10：晋级阈值已下放至 `SkillStore::promote_if_qualified`（usage_count>=3 且
    /// success_rate>0.7）。本常量保留为文档锚点·不再作判定真相源。
    /// 旧阈值 1（一次复用即转正）已废·改为 3 防过早晋级伪技能。
    const SKILL_PROMOTE_SUCCESS_THRESHOLD: u64 =
        agent_skill::SKILL_PROMOTE_USAGE_THRESHOLD;

    /// 🔴 越用越强接通点 ①：按当前 goal 文本从已抽技能库召回 top-N 相关技能。
    ///
    /// 不限 `state=Active`（自抽技能恒 `Draft`·若只看 Active 等于库永远召不回·断链根因）。
    /// 纯读 `skill_store`·不引重 IO。按 goal 命中 trigger_keywords / 步骤动作 / 名称描述打分·
    /// 取分 > 0 的 top-N。库空 / 无匹配 → 返回空（调用方据此不注入·不 panic）。
    fn recall_learned_skills(&self, goal: &str, top_n: usize) -> Vec<agent_skill::SkillEntity> {
        let goal_lower = goal.to_lowercase();
        let store = self.skill_store.lock().unwrap();
        let mut scored: Vec<(agent_skill::SkillEntity, f64)> = store
            .search_skills("", None, None)
            .into_iter()
            .map(|skill| {
                let mut score = 0.0_f64;
                for kw in &skill.index.trigger_keywords {
                    if !kw.is_empty() && goal_lower.contains(&kw.to_lowercase()) {
                        score += 0.3;
                    }
                }
                for step in &skill.steps {
                    if !step.action.is_empty() && goal_lower.contains(&step.action.to_lowercase()) {
                        score += 0.2;
                    }
                }
                if !skill.name.is_empty() && goal_lower.contains(&skill.name.to_lowercase()) {
                    score += 0.2;
                }
                // 复用越成功权重越高（越用越强：已被验证的技能优先召回）。
                score += skill.metrics.success_rate * 0.2;
                (skill, score)
            })
            .filter(|(_, score)| *score > 0.0)
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        scored.truncate(top_n);
        scored.into_iter().map(|(s, _)| s).collect()
    }

    /// 把召回到的技能格式化成注入 system prompt 的简短摘要行（名 + 动作序列摘要）。
    /// 控制长度：每条技能动作序列最多列前 6 个动作。
    fn format_learned_skills(skills: &[agent_skill::SkillEntity]) -> Vec<String> {
        skills
            .iter()
            .map(|s| {
                let actions: Vec<&str> = s
                    .steps
                    .iter()
                    .take(6)
                    .map(|step| step.action.as_str())
                    .collect();
                format!("「{}」: {}", s.name, actions.join(" → "))
            })
            .collect()
    }

    /// 🔴 越用越强接通点 ②：本轮被真复用的技能记一次复用结果（成功/失败）。
    ///
    /// `update_metrics`（usage+1·成功累计）→ 调 `SkillStore::promote_if_qualified`（D-10：
    /// `usage_count>=3 && success_rate>0.7` 且仍 `Draft` → 晋级 `Active`·经复用验证转正）
    /// → persist 回 `skills/extracted_skills.json`。找不到技能 / persist 失败都不崩（如实告警）。
    fn record_skill_reuse(&self, skill_id: &str, success: bool, execution_time_ms: u64) {
        let snapshot = {
            let mut store = self.skill_store.lock().unwrap();
            if store.update_metrics(skill_id, success, execution_time_ms).is_none() {
                return; // 库里没这条·静默
            }
            // D-10：晋级判定下放 SkillStore（单一真相源·usage>=3 && success_rate>0.7）。
            store.promote_if_qualified(skill_id);
            store.search_skills("", None, None) // 全量快照（持久化用）
        };
        if let Ok(json) = serde_json::to_vec(&snapshot) {
            if let Err(e) = self
                .state_store
                .write(std::path::Path::new("skills/extracted_skills.json"), &json)
            {
                tracing::warn!("[skill] 复用计数 persist 失败: {e}");
            }
        }
    }

    /// D-10：复用判定 —— 召回技能是否在本轮被「真复用」。
    ///
    /// 三道闸门（全过才算真复用·防伪复用污染晋级）：
    /// 1. **preconditions ⊆ goal**：技能每个 precondition 字符串须作为子串出现在 `goal`（场景
    ///    上下文）中（空 = 恒满足）。语义：前置条件描述适用场景，须与当前目标契合。
    /// 2. **step.order 严格递增**：技能步骤按 `step.order` 升序后，每个 `step.action` 须出现在
    ///    `succeeded_in_order`（本轮成功执行的工具名·按执行序）中，且其执行序号严格大于前一步
    ///    的执行序号。语义：动作序列不仅都跑了，而且按技能定义的顺序跑通（防乱序伪复用）。
    /// 3. **postconditions ⊆ succeeded_tools**：技能每个 postcondition 字符串须作为成功执行的
    ///    工具名出现（空 = 恒满足）。语义：后置条件描述期望达成的工具/状态，以工具名为锚。
    ///
    /// 旧判定（仅 `all steps in succeeded_tools`·无序·无 pre/post 校验）已废。
    fn skill_reuse_matches(
        skill: &agent_skill::SkillEntity,
        succeeded_in_order: &[String],
        goal: &str,
    ) -> bool {
        use std::collections::HashSet;

        if skill.steps.is_empty() {
            return false;
        }

        // 1. preconditions ⊆ goal（子串·大小写不敏感·空跳过）
        let goal_lower = goal.to_lowercase();
        for pre in &skill.preconditions {
            if !pre.is_empty() && !goal_lower.contains(&pre.to_lowercase()) {
                return false;
            }
        }

        // 2. step.order 严格递增：按 order 升序，每个 action 须在 succeeded_in_order 中出现·
        //    且其出现位置严格大于上一步（从上次命中点之后查找·正确处理同 action 多步）。
        let mut sorted_steps: Vec<&agent_skill::SkillStep> = skill.steps.iter().collect();
        sorted_steps.sort_by_key(|s| s.order);
        let mut search_from: usize = 0;
        for step in &sorted_steps {
            match succeeded_in_order[search_from..]
                .iter()
                .position(|a| a == &step.action)
            {
                Some(rel) => {
                    // 命中位置 = search_from + rel；下次从其后查找（严格递增·允许同 action 下一条）。
                    search_from = search_from + rel + 1;
                }
                None => return false, // 该 action 未出现（或之后无更多出现）→ 非真复用
            }
        }

        // 3. postconditions ⊆ succeeded_tools 集合（精确工具名·空跳过）
        let succeeded_set: HashSet<&str> =
            succeeded_in_order.iter().map(|s| s.as_str()).collect();
        for post in &skill.postconditions {
            if !post.is_empty() && !succeeded_set.contains(post.as_str()) {
                return false;
            }
        }

        true
    }

    /// D-11：从 tool 结果列表（`{tool_name, status}` JSON 数组·按执行序）构建 [`ExecutionTrace`]。
    ///
    /// 供 `run_agentic_loop_with` / `reply_once_ex` 等路径把本轮工具执行记成学习闭环的输入。
    /// 空 tool 结果 → Success（无操作视为干净·与 `from_reasoning_outcome` 一致）。
    fn build_trace_from_tool_results(
        tool_results: &[serde_json::Value],
        task_id: &str,
        agent_id: &str,
        timestamp_ms: u64,
    ) -> crate::learning_loop::ExecutionTrace {
        use crate::learning_loop::{ExecutionResult, ExecutionStep, ExecutionTrace};

        let mut steps = Vec::new();
        let mut tools_used: Vec<String> = Vec::new();
        let mut all_success = true;
        let mut any_success = false;
        for (i, r) in tool_results.iter().enumerate() {
            let action = r
                .get("tool_name")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string();
            let success = r.get("status").and_then(|v| v.as_str()) == Some("completed");
            steps.push(ExecutionStep {
                step_id: format!("tool-{i}"),
                order: (i + 1) as u32,
                action: action.clone(),
                duration_ms: 0,
                success,
                skill_id: None,
            });
            if !tools_used.contains(&action) {
                tools_used.push(action);
            }
            if success {
                any_success = true;
            } else {
                all_success = false;
            }
        }
        let result = if steps.is_empty() || all_success {
            ExecutionResult::Success
        } else if any_success {
            ExecutionResult::Partial
        } else {
            ExecutionResult::Failure
        };
        ExecutionTrace {
            trace_id: format!("trace-{task_id}-{timestamp_ms}"),
            task_id: task_id.to_string(),
            agent_id: agent_id.to_string(),
            steps,
            result,
            total_time_ms: 0,
            tools_used,
            skills_used: Vec::new(),
            timestamp_ms,
        }
    }

    /// D-11：学习闭环接通 helper —— 从一条执行轨迹记录学习结果（evaluate → evidence +
    /// extract_skill → upsert_with_embedding）。
    ///
    /// **路径接通**（V5.0 学习闭环 Step 2 评估 + Step 3 抽象·原仅 self_drive 路径调）：
    /// - `learning_loop::evaluate(trace)` → 若有 memorable 信号 → 落 evidence
    ///   `evidence/learning/{source}_{trace_id}.json`（`source` 区分 4 路径·防文件名冲突）。
    /// - `learning_loop::extract_skill_from_trace(trace, now)` → 若抽到技能（干净成功 + ≥2 步）
    ///   → `LocalDeterministicEmbedding` 生成 embedding（D-2 Onnx 不可用时确定性降级·与 D-6
    ///   回填 pg 同策略）→ `SkillStore::upsert_with_embedding`（D-3 向量索引）+
    ///   `register_skill_as_capability` + persist。
    ///
    /// 4 调用路径：`process_task`（末尾）/ `tick_functional_roster_reasoning`（每 agent tick 后）/
    /// `run_agentic_loop_with`（本轮末尾）/ `reply_once_ex`（末尾）。全 best-effort·失败不崩。
    fn record_learning_outcome(
        &self,
        trace: &crate::learning_loop::ExecutionTrace,
        source: &str,
    ) {
        let now = chrono::Utc::now();

        // 1. evaluate → evidence（有 memorable 信号才落盘·V5.0 :1164 避免记忆冗余膨胀）
        let eval = crate::learning_loop::evaluate(trace);
        if !eval.memorable.is_empty() {
            let ev_dir = self.storage_path.join("evidence").join("learning");
            let _ = std::fs::create_dir_all(&ev_dir);
            let ev_path = ev_dir.join(format!(
                "{source}_{}.json",
                trace.trace_id.replace(':', "_")
            ));
            let ev = serde_json::json!({
                "source": source,
                "trace_id": trace.trace_id,
                "task_id": trace.task_id,
                "agent_id": trace.agent_id,
                "result": format!("{:?}", trace.result),
                "steps_count": trace.steps.len(),
                "memorable": eval.memorable,
                "summary": eval.summary,
                "recorded_at": now.to_rfc3339(),
            });
            let _ =
                std::fs::write(&ev_path, serde_json::to_string_pretty(&ev).unwrap_or_default());
        }

        // 2. extract_skill_from_trace → upsert_with_embedding + register + persist
        if let Some(skill) = crate::learning_loop::extract_skill_from_trace(trace, now) {
            self.register_skill_as_capability(&skill);
            let embedder = crate::embedding::LocalDeterministicEmbedding::default();
            let embed_input = format!("{} {}", skill.name, skill.description);
            let embedding =
                crate::embedding::EmbeddingProvider::embed(&embedder, &embed_input)
                    .unwrap_or_default();
            let snapshot = {
                let mut store = self.skill_store.lock().unwrap();
                store.upsert_with_embedding(skill, embedding);
                store.search_skills("", None, None)
            };
            if let Ok(json) = serde_json::to_vec(&snapshot) {
                if let Err(e) = self.state_store.write(
                    std::path::Path::new("skills/extracted_skills.json"),
                    &json,
                ) {
                    tracing::warn!("[d11] skill persist 失败 ({source}): {e}");
                }
            }
        }
    }

    /// B5/L3 状态监控：把一条自驱执行轨迹推入近窗 buffer（有界）并对全窗做异常检测。
    ///
    /// `detect_anomalies` 是纯函数（样本不足返回空·不误判）。返回检出的异常（HighFailureRate /
    /// RecurringFailure）·调用方据此存预警记忆 + 升级 L5 审查。让 self_monitor 真接自驱主循环。
    pub fn observe_trace_and_detect(
        &self,
        trace: crate::learning_loop::ExecutionTrace,
    ) -> Vec<crate::self_monitor::Anomaly> {
        let mut buf = self.recent_traces.lock().unwrap();
        buf.push_back(trace);
        while buf.len() > MONITOR_TRACE_WINDOW {
            buf.pop_front();
        }
        let window: Vec<crate::learning_loop::ExecutionTrace> = buf.iter().cloned().collect();
        crate::self_monitor::detect_anomalies(
            &window,
            &crate::self_monitor::SelfMonitorConfig::default(),
        )
    }

    /// D-12：将 self_monitor 检出的结构化建议映射到 `active_constraints`，单调收紧风险预算/
    /// L5 审查/封锁 step。返回实际应用的反馈条数。
    pub fn apply_anomaly_feedback(&self, anomalies: &[crate::self_monitor::Anomaly]) -> usize {
        use crate::self_monitor::SuggestedAction;
        use agentx_soul::drive::RiskLevel;
        let mut applied = 0usize;
        let mut constraints = self.active_constraints.lock().unwrap();
        for a in anomalies {
            match &a.suggested_action_structured {
                SuggestedAction::ReduceRiskBudget => {
                    // 高风险预算（High）降到 Medium；已 Medium/Low 不放宽。
                    if constraints.risk_budget == RiskLevel::High {
                        constraints.risk_budget = RiskLevel::Medium;
                        applied += 1;
                    }
                }
                SuggestedAction::RequireL5Review => {
                    if !constraints.require_l5_review {
                        constraints.require_l5_review = true;
                        applied += 1;
                    }
                }
                SuggestedAction::BlockStep { step_id } => {
                    if !constraints.blocked_steps.contains(step_id) {
                        constraints.blocked_steps.push(step_id.clone());
                        applied += 1;
                    }
                }
            }
        }
        applied
    }

    /// B3/B4：daemon 启动登记 builtin 工具能力进注册表（单一源=allowed_tool_names·防漂移）。
    /// 返回登记数。让注册表 live（职能 agent 可检索）；MCP/产品能力后续按需登记。
    pub fn load_capability_registry(&self) -> usize {
        let catalog = agentx_soul::conversation::ConversationAutonomyEngine::allowed_tool_names(
            &agentx_soul::conversation::AgentXConversationInput::default(),
        );
        let mut reg = self.capability_registry.lock().unwrap();
        let mut n = reg.register_builtin(&catalog);
        // B3/B4：把办公套件能力也登记进可检索注册表（职能 agent 按任务检索办公能力·source=Office）。
        // 失败如实告警不崩（注册表少办公能力·不影响 daemon 起来）。
        match crate::office_bridge::register_office_into_search_registry(&mut reg) {
            Ok(office_n) => n += office_n,
            Err(e) => tracing::warn!("[office] 可检索注册表 seed 办公能力失败: {e}"),
        }
        n
    }

    /// B3 适配器矩阵（声明半边）：从 `tools/external_tools.json` 加载 operator 声明的外部工具
    /// （API/CLI 类）登记进可检索注册表·职能 agent 即可检索发现。返回登记数（缺省=0=无变化）。
    pub fn load_external_tools(&self) -> usize {
        let rel = std::path::Path::new("tools/external_tools.json");
        let json = match self.state_store.read_to_string(rel) {
            Some(s) => s,
            None => return 0,
        };
        self.capability_registry
            .lock()
            .unwrap()
            .register_external_tools(&json)
    }

    /// B4：按 query 检索能力（id, name, summary）·供职能 agent/tool.search 消费。
    pub fn capability_search(&self, query: &str) -> Vec<(String, String, String)> {
        self.capability_registry
            .lock()
            .unwrap()
            .search(query)
            .iter()
            .map(|c| (c.id.clone(), c.name.clone(), c.summary.clone()))
            .collect()
    }

    /// D-4：向量化能力检索——优先用 embedding 向量检索 pg `skill_embeddings` 表·
    /// 合并子串检索结果·按职能过滤·去重返回。
    ///
    /// 比 [`capability_search`](Self::capability_search) 多走 pgvector ANN 语义检索·
    /// 能命中子串匹配不到的近义表述（如「记账」命中「ledger 凭证录入」）。
    ///
    /// # 降级
    /// - PG 未接 / embedding provider 未配 → 返回 None（调用方走 [`capability_search`]）；
    /// - query embed 失败 → 返回 None；
    /// - pg 向量检索失败 → `search_with_embedding` 内部降级纯子串（仍返回 Some）。
    ///
    /// # 参数
    /// - `query`：原始查询文本；
    /// - `function`：当前 agent 职能（按 visible_to 过滤）。
    ///
    /// # 返回
    /// `Some(Vec<(id, name, summary, score)>)`：向量命中 + 子串命中合并·向量在前。
    /// score = 0.0 表示子串命中（无向量分数）·向量命中的 score = 1 - cosine_distance。
    pub async fn capability_search_with_embedding(
        &self,
        query: &str,
        function: &crate::agent_function::AgentFunction,
    ) -> Option<Vec<(String, String, String, f64)>> {
        // 创建 MemoryManager 取 pg_backend + embedding_provider（复用现有 init 路径）。
        // 注：每次创建新的 MemoryManager 会重连 PG·有性能开销·但遵循现有 daemon 模式
        // （init_memory_manager_with_pg 在多处调用点都创建新实例）。后续优化可把 pg_backend
        // 缓存为 RuntimeShell 字段。
        let principal_id = Self::resolve_principal_id(&self.storage_path, "daemon");
        let memory = Self::init_memory_manager_with_pg(
            &self.storage_path,
            &principal_id,
            &self.storage_path,
        )
        .await;
        let backend = memory.pg_backend()?.clone();
        let provider = memory.embedding_provider()?.clone();
        let embedding = provider.embed(query).ok()?;
        let reg = self.capability_registry.lock().unwrap();
        let hits = reg
            .search_with_embedding(query, &embedding, backend.as_ref(), function)
            .await;
        // score 暂记 0.0（向量分数在 search_with_embedding 内部已用于排序·
        // 此处只返回 id/name/summary·不回传 score·避免接口耦合 pgvector 内部计算）。
        Some(
            hits.into_iter()
                .map(|c| (c.id, c.name, c.summary, 0.0))
                .collect(),
        )
    }

    /// B4：某职能的能力包（id 列表）·设计文档 §4.3。
    pub fn capabilities_for_function(
        &self,
        function: &crate::agent_function::AgentFunction,
    ) -> Vec<String> {
        self.capability_registry
            .lock()
            .unwrap()
            .for_function(function)
            .iter()
            .map(|c| c.id.clone())
            .collect()
    }

    /// 当前注册能力总数。
    pub fn capability_count(&self) -> usize {
        self.capability_registry.lock().unwrap().len()
    }

    /// B1/B6：从 `roster/functional_agents.json`（经 state_store）加载并起职能 agent 团队。
    /// 返回起的数量。文件缺失/坏 = 0 = 空名册 = 旧行为不变（绝不让坏配置崩 daemon）。
    ///
    /// 支持两种配置：① 数组（operator 手写每个职能/名字）② 简写裸字符串 `"builtin-workforce"`
    /// → 起标准六职能团队（运营/财务/客服/营销/行政/招聘·B6 团队定义·免手写）。
    pub fn load_functional_roster(&self) -> usize {
        let rel = std::path::Path::new("roster/functional_agents.json");
        let json = match self.state_store.read_to_string(rel) {
            Some(s) => s,
            None => return 0,
        };
        let trimmed = json.trim();
        let specs = if trimmed == "\"builtin-workforce\"" || trimmed == "builtin-workforce" {
            crate::functional_agent::builtin_workforce_specs()
        } else {
            crate::functional_agent::parse_roster_config(&json)
        };
        if specs.is_empty() {
            return 0;
        }
        self.fleet_roster
            .with_local(|roster| roster.spawn_from_specs(&specs))
    }

    /// B1：daemon 主循环每拍推进职能 agent 名册一步（消费各 agent 待收消息）。
    /// 返回本拍处理的消息数；空名册=0=no-op。
    pub fn tick_functional_roster(&self) -> usize {
        self.fleet_roster.with_local(|roster| roster.tick())
    }

    /// WP-F2：daemon 主循环每拍真驱动职能 agent 跑 LLM reasoning（取代占位 `tick_functional_roster`）。
    ///
    /// 🔴 std::sync::Mutex 不可跨 await：严格「持锁→drain+clone→释放锁→无锁 await」。
    /// 1. 拿锁，遍历活跃 agent，对每个 `drain_inbox` 取本拍消息，clone 出
    ///    `(id, function, persona, msgs)`，**立刻 drop 锁**（绝不持锁 await，否则死锁/Send 编译错）。
    /// 2. 释放锁后，仅对 **inbox 非空** 的 agent 跑 reasoning（空=skip·不空转烧 LLM 配额）：
    ///    算能力包 → set_phase(Reasoning) → goal=本拍消息 payload 拼接 →
    ///    `run_agentic_loop_with(.., Some(function), capability_ids, ..)` → 写 evidence → set_phase(Idle)。
    ///
    /// 返回本拍真跑了 reasoning 的 agent 数；空名册 / 全空 inbox = 0 = no-op。
    pub async fn tick_functional_roster_reasoning(&self, now_ms: u64) -> usize {
        // ── 临界区：drain + clone，立即释放锁（绝不跨 await）──────────────────────────────
        let batches: Vec<(
            String,
            crate::agent_function::AgentFunction,
            crate::persona::AgentPersona,
            Vec<crate::agent_comm::AgentMessage>,
        )> = {
            self.fleet_roster.with_local(|roster| {
                let active_ids: Vec<String> = roster
                    .list()
                    .iter()
                    .filter(|a| a.is_active())
                    .map(|a| a.id.clone())
                    .collect();
                let mut out = Vec::new();
                for id in active_ids {
                    // function/persona 必须在锁内 clone 出来（drain_inbox 后 get 借用冲突，先取元信息）。
                    let meta = roster
                        .get(&id)
                        .map(|a| (a.function.clone(), a.persona.clone()));
                    let Some((function, persona)) = meta else {
                        continue;
                    };
                    let msgs = roster.drain_inbox(&id);
                    out.push((id, function, persona, msgs));
                }
                out
            })
        }; // ← 锁在此释放，下面全程无锁 await

        let mut ran = 0usize;
        for (id, function, persona, msgs) in batches {
            // inbox 空 = no-op，不调 LLM（六 agent 不空转烧配额）。
            if msgs.is_empty() {
                continue;
            }

            let capability_ids = self.capabilities_for_function(&function);

            // 进入 reasoning 相位（短临界区重拿锁）。
            {
                self.fleet_roster.with_local(|roster| {
                    roster.set_phase(&id, crate::functional_agent::FunctionalAgentPhase::Reasoning);
                });
            }

            // goal = 本拍 drain 的消息 payload 拼接（发件人 → 内容）。
            let goal = msgs
                .iter()
                .map(|m| format!("[来自 {}] {}", m.sender_agin, m.payload))
                .collect::<Vec<_>>()
                .join("\n");

            let receipt = self
                .run_agentic_loop_with(
                    &goal,
                    &id,
                    &persona,
                    Some(&function),
                    &capability_ids,
                    now_ms,
                    None,
                )
                .await;

            // 🔴 D-11 学习闭环接通（functional_tick 路径）：从 receipt 提取 `_learning_trace`
            // 后记一次学习结果（source=functional_tick·与 agentic_loop 路径区分·便于审计归因）。
            // best-effort·失败不崩·不影响 tick 主链。
            if let Some(trace) = Self::extract_learning_trace(&receipt) {
                self.record_learning_outcome(&trace, "functional_tick");
            }

            // 写 evidence（按 agent id 一份·便于巡检）。
            let ev = serde_json::json!({
                "agent_id": &id,
                "function": function.code(),
                "messages_consumed": msgs.len(),
                "capability_ids": &capability_ids,
                "receipt": receipt,
                "ran_at": Utc::now().to_rfc3339(),
            });
            let ev_dir = self.storage_path.join("evidence");
            let _ = std::fs::create_dir_all(&ev_dir);
            let ev_path =
                ev_dir.join(format!("functional_reasoning_{}.json", id.replace(':', "_")));
            let _ = std::fs::write(&ev_path, serde_json::to_string_pretty(&ev).unwrap_or_default());

            // 回到 Idle（短临界区重拿锁）。
            {
                self.fleet_roster.with_local(|roster| {
                    roster.set_phase(&id, crate::functional_agent::FunctionalAgentPhase::Idle);
                });
            }

            ran += 1;
        }

        ran
    }

    /// B1：把一条任务按职能派给某活跃职能 agent 实例（负载均衡）。返回被选中的 agent id。
    pub fn dispatch_to_functional_agent(
        &self,
        function: &crate::agent_function::AgentFunction,
        sender: &str,
        payload: &str,
    ) -> Option<String> {
        self.fleet_roster
            .with_local(|roster| roster.dispatch_to_function(function, sender, payload))
    }

    /// B1：当前职能 agent 名册快照（id, 职能码, 相位）·供状态/evidence。
    pub fn functional_roster_snapshot(&self) -> Vec<(String, String, &'static str)> {
        use crate::functional_agent::FunctionalAgentPhase as P;
        self.fleet_roster.with_local(|roster| {
            roster
                .list()
                .iter()
                .map(|a| {
                    let phase = match a.phase {
                        P::Spawned => "spawned",
                        P::Idle => "idle",
                        P::Reasoning => "reasoning",
                        P::Running => "running",
                        P::Waiting => "waiting",
                        P::Stopped => "stopped",
                    };
                    (a.id.clone(), a.function.code(), phase)
                })
                .collect()
        })
    }

    /// 清空 per-scenario LLM 客户端缓存。写入新 llm.json / llm_routing.json 后调用，
    /// 使下一次 `reply_once_ex` / 自驱推理经 `resilient_for` 用新配置重建客户端（无需重启进程）。
    /// 用于 applet「设置」表单保存 LLM 配置后立即生效（agentx-api `/api/v1/ax/llm-config`）。
    pub fn reload_llm(&self) {
        self.llm_clients.lock().unwrap().clear();
    }

    /// 取或建 per-scenario ResilientLlmClient,缓存复用使断路器跨请求持久。
    fn resilient_for(
        &self,
        scenario: Scenario,
    ) -> Result<std::sync::Arc<ResilientLlmClient>, String> {
        {
            let cache = self.llm_clients.lock().unwrap();
            if let Some(c) = cache.get(&scenario) {
                return Ok(std::sync::Arc::clone(c));
            }
        }
        let network: std::sync::Arc<dyn agentx_mechanism::network::NetworkAccess> =
            std::sync::Arc::new(agentx_mechanism::reqwest_network::ReqwestNetwork::new());

        // 网关模式检测：从 runtime_credential sidecar 读 principal_id + api_secret。
        let gateway_signer: Option<std::sync::Arc<dyn agentx_soul::model_access::client::AgentHmacSigner>> = {
            crate::registration::read_runtime_credential_plaintext(&self.storage_path)
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                .and_then(|rc| {
                    let api_secret = rc.get("api_secret").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                    let agent_id = rc.get("agent_id").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                    if api_secret.is_empty() || agent_id.is_empty() {
                        return None;
                    }
                    let is_agin = agent_id.contains(':') && !agent_id.starts_with("agent:");
                    if is_agin {
                        return None;
                    }
                    let principal_id = if agent_id.starts_with("agent:") {
                        agent_id
                    } else {
                        format!("agent:{agent_id}")
                    };
                    Some(std::sync::Arc::new(crate::gateway_signer::GatewayHmacSigner::new(
                        principal_id, api_secret,
                    )) as std::sync::Arc<dyn agentx_soul::model_access::client::AgentHmacSigner>)
                })
        };

        let storage = std::path::Path::new(&self.storage_path);
        let client = if let Some(routing) = LlmRoutingConfig::load_from_sidecar(storage) {
            // OAuth → access_token materialize into endpoint.api_key for this request chain.
            let routing = crate::llm_profiles::materialize_routing_for_scenario(
                storage, &routing, scenario,
            )
            .map_err(|e| e.to_string())?;
            // 先尝试普通路径；若因 api_key 缺失失败且 signer 可用 → 改用 HMAC 网关路径。
            match ResilientLlmClient::for_scenario(&routing, scenario, network.clone()) {
                Ok(c) => c,
                Err(agentx_soul::model_access::client::LlmError::MissingApiKeyRef) if gateway_signer.is_some() => {
                    ResilientLlmClient::for_scenario_with_hmac_signer(
                        &routing, scenario, network, gateway_signer.unwrap(),
                    ).map_err(|e| e.to_string())?
                }
                Err(e) => return Err(e.to_string()),
            }
        } else {
            let llm_config = LlmConfig::load_from_sidecar(storage).unwrap_or_default();
            let llm_config = crate::llm_profiles::materialize_endpoint_for_request(storage, &llm_config)
                .unwrap_or(llm_config);
            if llm_config.api_key.trim().is_empty() {
                if let Some(signer) = gateway_signer {
                    // 网关模式：api_key 为空 → HMAC 路径（跳过 api_key 验证）。
                    ResilientLlmClient::from_endpoint_with_hmac_signer(llm_config, network, signer)
                        .map_err(|e| e.to_string())?
                } else {
                    // api_key 空且无 signer → 让 validate 产出清晰错误。
                    ConversationAutonomyEngine::validate_llm_config(&llm_config).map_err(|e| e.to_string())?;
                    ResilientLlmClient::from_endpoint(llm_config, network).map_err(|e| e.to_string())?
                }
            } else {
                ConversationAutonomyEngine::validate_llm_config(&llm_config).map_err(|e| e.to_string())?;
                ResilientLlmClient::from_endpoint(llm_config, network).map_err(|e| e.to_string())?
            }
        };
        let arc = std::sync::Arc::new(client);
        let mut cache = self.llm_clients.lock().unwrap();
        let entry = cache.entry(scenario).or_insert_with(|| std::sync::Arc::clone(&arc));
        Ok(std::sync::Arc::clone(entry))
    }

    // ─── T3-1：principal_id 规范化辅助 ───────────────────────────────────────────
    //
    // 隔离键必须是权威 principal_id（`agent:<uuid>`），而非 AGIN 串。
    // 来源优先级（与 im_conversation.rs:461-504 对齐）：
    //   ① runtime_credential.json 的 agent_id 字段（裸 UUID → 补 agent: 前缀；已有 agent: → 直接用；
    //     AGIN 串/多冒号非 agent: → None，fallback）
    //   ② 明文 AGIN card sidecar 的 principal_id 字段（已是 agent:<uuid>）
    //   ③ fallback：传入的 agin_str（保持旧行为，不新造裸 UUID）
    //
    // principal_id 不可得时退化到 agin_str（过渡；不造新裸 UUID，与 im_conversation 一致）。

    fn resolve_principal_id(storage_path: &std::path::Path, agin_str: &str) -> String {
        // ① runtime_credential sidecar → agent_id 字段
        let from_rc: Option<String> = crate::registration::read_runtime_credential_plaintext(storage_path)
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|rc| {
                let agent_id = rc.get("agent_id").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                // AGIN 串：含多个 ':' 且不以 "agent:" 开头 → 不是 principal_id，返 None fallback。
                let is_agin = agent_id.contains(':') && !agent_id.starts_with("agent:");
                if agent_id.is_empty() || is_agin {
                    None
                } else if agent_id.starts_with("agent:") {
                    Some(agent_id)
                } else {
                    // 裸 UUID → 补前缀。
                    Some(format!("agent:{agent_id}"))
                }
            });
        if let Some(pid) = from_rc {
            return pid;
        }
        // ② AGIN card plaintext sidecar → card.principal_id
        if let Some(pid) = crate::agent_id::load_agent_id_card_plaintext(storage_path)
            .and_then(|card| card.principal_id)
        {
            return pid;
        }
        // ③ fallback：保留旧行为（agin_str），不新造裸 UUID。
        agin_str.to_string()
    }

    // ─── T2-1 / T2-2：memory 初始化辅助 ─────────────────────────────────────────
    //
    // T2-1：daemon 启动时连 PG（DATABASE_URL / AX_DATABASE_URL 外部 PG 优先；
    //       未设则 WP-F.2 嵌入式 PG always-on：spawn home/runtime/pg bundle，
    //       并注册为 ConversationContext 共享池，IM 会话历史同一套库）
    //       → 构 PgMemoryBackend → memory.set_pg_backend(backend, agent_id)。
    //       PG 不可用时保持纯内存/本地 JSON 降级。
    //
    // T2-2：尝试从 llm_routing.json/llm.json sidecar 读 Embedding profile 构
    //       LlmHttpEmbedding；有配置 → set_embedding_provider(LlmHttpEmbedding)；
    //       无配置或 profile 缺失 → 保留 LocalDeterministicEmbedding 降级。

    /// 创建并初始化 MemoryManager：T2-1 PG 接线 + T2-2 embedding provider 选择。
    ///
    /// `storage_path`：memory 目录的父目录（memory 子目录由本函数生成）。
    /// `agent_id`：按 agent 隔离 PG 存储（应为权威 agin；空字符串时 PG 隔离退化但仍工作）。
    /// `home`：agentx home 目录（用于读 llm_routing.json/llm.json）。
    ///
    /// PG 连接失败 / embedding profile 缺失时静默降级，不 panic。
    async fn init_memory_manager_with_pg(
        storage_path: &std::path::Path,
        agent_id: &str,
        home: &std::path::Path,
    ) -> MemoryManager {
        let mem_dir = storage_path.join("memory");
        let mut mgr = MemoryManager::new(mem_dir);
        let _ = mgr.load_state();

        // T2-2：优先用真 LLM HTTP embedding（Embedding scenario profile）；降级 LocalDeterministic。
        let embedding_provider: std::sync::Arc<dyn crate::embedding::EmbeddingProvider> =
            if let Some(llm_emb) = crate::embedding::LlmHttpEmbedding::from_sidecar(home) {
                tracing::info!("memory: using LlmHttpEmbedding provider (Embedding scenario profile found)");
                std::sync::Arc::new(llm_emb)
            } else {
                tracing::debug!("memory: LlmHttpEmbedding not configured, falling back to LocalDeterministicEmbedding");
                std::sync::Arc::new(LocalDeterministicEmbedding::default())
            };
        mgr.set_embedding_provider(embedding_provider);

        // T2-1：尝试连 PG。优先 DATABASE_URL / AX_DATABASE_URL（外部 PG·开发/测试兜底）；
        // 未设 → WP-F.2 自带数据库模式：spawn 嵌入式 PG（home/runtime/pg bundle，
        // registry 保证 daemon 多初始化点共享同一实例，幂等安全）。
        let db_url = std::env::var("DATABASE_URL")
            .ok()
            .or_else(|| std::env::var("AX_DATABASE_URL").ok());
        let backend_result = if let Some(url) = db_url {
            crate::pg_embedded::PgMemoryBackend::connect_external(&url).await
        } else {
            crate::pg_embedded::PgMemoryBackend::connect_embedded(home).await
        };
        match backend_result {
            Ok(backend) => {
                // 确保 schema 就绪（幂等，维度用 DEFAULT_EMBEDDING_DIM=384）。
                if let Err(e) = backend
                    .ensure_schema(crate::embedding::DEFAULT_EMBEDDING_DIM)
                    .await
                {
                    tracing::warn!(
                        "memory: PG schema init failed (falling back to in-memory): {e}"
                    );
                } else {
                    // WP-F.2：同一套库接通 IM 会话历史/persona/relationship——
                    // 注册为 ConversationContext 进程级共享池（之后 shared_pool_from_env
                    // 直接命中，无需 DATABASE_URL）。失败仅 warn，IM 历史走 IM API fallback。
                    let shared_pool = std::sync::Arc::new(backend.pool().clone());
                    if let Err(e) =
                        crate::context::ConversationContext::register_shared_pool(shared_pool)
                            .await
                    {
                        tracing::warn!(
                            "memory: register conversation shared pool failed (non-fatal): {e}"
                        );
                    }
                    let backend_arc = std::sync::Arc::new(backend);
                    mgr.set_pg_backend(backend_arc, agent_id);
                    tracing::info!(
                        "memory: pgvector backend connected; agent_id={agent_id} (embedded always-on)"
                    );
                }
            }
            Err(e) => {
                tracing::debug!(
                    "memory: PG not available (falling back to in-memory/local JSON): {e}"
                );
            }
        }

        mgr
    }

    /// 同步版本的 `init_memory_manager_with_pg`，用于非 async 调用点。
    ///
    /// 在已有 tokio runtime 的上下文中用 `block_in_place`；
    /// 否则（单元测试/纯同步）临时创建 Runtime。
    fn init_memory_manager_sync(
        storage_path: &std::path::Path,
        agent_id: &str,
        home: &std::path::Path,
    ) -> MemoryManager {
        let storage_path = storage_path.to_path_buf();
        let agent_id = agent_id.to_string();
        let home = home.to_path_buf();
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => tokio::task::block_in_place(|| {
                handle.block_on(Self::init_memory_manager_with_pg(
                    &storage_path,
                    &agent_id,
                    &home,
                ))
            }),
            Err(_) => tokio::runtime::Runtime::new()
                .expect("init_memory_manager_sync: failed to create runtime")
                .block_on(Self::init_memory_manager_with_pg(
                    &storage_path,
                    &agent_id,
                    &home,
                )),
        }
    }

    fn pidfile_rel() -> &'static std::path::Path {
        std::path::Path::new("agentx.pid")
    }

    pub fn read_pidfile(&self) -> Option<u32> {
        self.state_store
            .read_to_string(Self::pidfile_rel())
            .and_then(|content| content.trim().parse::<u32>().ok())
    }

    pub fn write_pidfile(&self, pid: u32) -> Result<(), RuntimeError> {
        self.state_store
            .write(Self::pidfile_rel(), pid.to_string().as_bytes())
            .map_err(|e| RuntimeError::Io(std::io::Error::other(e.to_string())))
    }

    fn remove_pidfile(&self) -> Result<(), RuntimeError> {
        self.state_store
            .remove(Self::pidfile_rel())
            .map_err(|e| RuntimeError::Io(std::io::Error::other(e.to_string())))
    }

    pub fn is_process_alive(pid: u32) -> bool {
        agentx_mechanism::process::is_pid_alive(pid)
    }

    pub fn start(&mut self, restart_policy: RestartPolicy) -> Result<u32, RuntimeError> {
        if let Some(existing_pid) = self.read_pidfile() {
            if Self::is_process_alive(existing_pid) {
                return Err(RuntimeError::AlreadyRunning(existing_pid));
            } else {
                let _ = self.remove_pidfile();
            }
        }

        let pid = self
            .process_control
            .spawn_detached(self.daemon_spawn_spec(restart_policy))
            .map_err(|e| RuntimeError::Io(std::io::Error::other(e.to_string())))?;
        self.write_pidfile(pid)?;
        self.process_guard = Some(ProcessGuard {
            pid,
            started_at: Utc::now(),
            restart_count: 0,
            max_restarts: 5,
            restart_policy,
        });
        self.started_at = Some(Utc::now());
        self.save_state()?;
        Ok(pid)
    }

    /// 后台 daemon 子进程的 spawn 规格（程序=当前可执行文件，参数/env 由编排层装配）。
    fn daemon_spawn_spec(
        &self,
        restart_policy: RestartPolicy,
    ) -> agentx_mechanism::process::SpawnSpec {
        let home = self.storage_path.to_string_lossy().to_string();
        agentx_mechanism::process::SpawnSpec {
            program: None,
            args: vec![
                "run-daemon".to_string(),
                "--home".to_string(),
                home.clone(),
                "--restart-policy".to_string(),
                match restart_policy {
                    RestartPolicy::Never => "never",
                    RestartPolicy::OnFailure => "on_failure",
                    RestartPolicy::Always => "always",
                }
                .to_string(),
            ],
            envs: vec![("AGENTX_HOME".to_string(), home)],
            null_stdio: true,
                cwd: None,
        }
    }

    pub async fn run_foreground_daemon(
        &mut self,
        restart_policy: RestartPolicy,
    ) -> Result<(), RuntimeError> {
        let pid = std::process::id();
        self.write_pidfile(pid)?;
        self.process_guard = Some(ProcessGuard {
            pid,
            started_at: Utc::now(),
            restart_count: 0,
            max_restarts: 5,
            restart_policy,
        });
        self.started_at = Some(Utc::now());
        self.save_state()?;
        // IM Talk 探针自愈：pidfile 已落盘且本进程存活，此刻重投影 running=true。
        // 修复 CLI 启动前投影（run_foreground_daemon_blocking）抓到上一轮死 pid →
        // agent-status.json 长期卡在 running=false/chat_ready=false 的竞态。
        if let Err(e) = crate::im_agent_status_projection::write_projection(&self.storage_path) {
            tracing::warn!(error = %e, "post-start agent-status projection failed (non-fatal)");
        }
        // A-5：daemon 启动时构造 Forge V2 客户端（base_url = FORGE_API_BASE_URL 或默认
        // http://127.0.0.1:18120·actor = daemon agin）。infallible——forge-api 实际不可达
        // 在工具调用时检测（client.task_command 失败 → failed_tool("forge-api ... failed")）。
        self.init_forge_client();
        // A-4：紧跟 forge_client 构造·复用其 Arc + fleet_roster Arc 建 ForgeScheduler。
        // forge-api 未配置时 scheduler=None·主循环跳过调度 tick（不阻塞）。
        self.init_forge_scheduler();
        self.run_daemon_loop().await;
        Ok(())
    }

    /// A-5：构造 Forge V2 客户端存入 `self.forge_client`（若已构造则覆盖·幂等）。
    ///
    /// - base_url：`FORGE_API_BASE_URL` 环境变量优先·缺省 `http://127.0.0.1:18120`
    ///   （forge-api 默认监听端口·见 forge_v2_client.rs 模块头注释）
    /// - actor：从 identity.json 读 daemon agin（principal_id·空串则用 "daemon"）
    ///
    /// 不做连通性检查——forge-api 在 daemon 启动后由 systemd/firstboot 异步拉起，
    /// 连通性在工具调用时按需检测。设 AX_FORGE_API_DISABLED=1 可强制关闭（forge_client=None）。
    pub fn init_forge_client(&mut self) {
        if std::env::var("AX_FORGE_API_DISABLED").as_deref() == Ok("1") {
            tracing::info!("[forge-client] AX_FORGE_API_DISABLED=1·三 forge_* 工具降级");
            self.forge_client = None;
            return;
        }
        let base_url = std::env::var("FORGE_API_BASE_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:18120".to_string());
        let actor = {
            let a = self.read_agin_from_identity();
            if a.is_empty() { "daemon".to_string() } else { a }
        };
        let client = std::sync::Arc::new(
            crate::forge_v2_client::ForgeV2Client::new(&base_url, &actor),
        );
        tracing::info!(
            "[forge-client] 构造 ForgeV2Client base_url={base_url} actor={actor}（forge-api 不可达时工具降级）"
        );
        self.forge_client = Some(client);
    }

    /// A-4：构造 Forge 主动调度器存入 `self.forge_scheduler`（若已构造则覆盖·幂等）。
    ///
    /// 复用 `self.forge_client`（A-5 已构造）的 Arc + `self.fleet_roster` 的 Arc 建
    /// [`ForgeScheduler::with_client`]。forge-api 未配置（`AX_FORGE_API_DISABLED=1` 或
    /// `forge_client` 为 None）时 `forge_scheduler = None`·主循环跳过调度 tick（不阻塞）。
    ///
    /// 必须在 [`init_forge_client`] 之后调（依赖 `forge_client` 已构造）。
    pub fn init_forge_scheduler(&mut self) {
        // forge-api 禁用或 forge_client 未构造 → scheduler 不启用。
        let Some(client) = self.forge_client.clone() else {
            tracing::info!("[forge-scheduler] forge_client=None·调度器不启用（主循环跳过 tick）");
            self.forge_scheduler = None;
            return;
        };
        let scheduler = crate::forge_scheduler::ForgeScheduler::with_client(
            client,
            self.fleet_roster.clone(),
        );
        tracing::info!(
            "[forge-scheduler] 构造 ForgeScheduler actor={}（每 tick 拉 inbox → 按职能派单 → 回写 Discuss）",
            scheduler.daemon_actor()
        );
        self.forge_scheduler = Some(std::sync::Arc::new(scheduler));
    }

    /// A-4：当前 forge_scheduler 是否已构造（测试/监控用）。
    pub fn forge_scheduler_is_ready(&self) -> bool {
        self.forge_scheduler.is_some()
    }

    /// A-4：取 forge_scheduler 的 Arc（测试/监控用·None = 未构造）。
    pub fn forge_scheduler(
        &self,
    ) -> Option<&std::sync::Arc<crate::forge_scheduler::ForgeScheduler>> {
        self.forge_scheduler.as_ref()
    }

    /// A-4：写 forge_scheduler tick evidence 到 `evidence/forge_scheduler_tick.json`。
    /// 报告为空时不写（no-op tick 不留证据）。`agin` = 本 daemon 的 principal_id。
    pub fn write_forge_scheduler_tick_evidence(
        &self,
        agin: &str,
        daemon_actor: &str,
        report: &crate::forge_scheduler::SchedulerTickReport,
    ) {
        if report.is_empty() {
            return;
        }
        let ev = serde_json::json!({
            "agin": agin,
            "daemon_actor": daemon_actor,
            "inbox_pulled": report.inbox_pulled,
            "dispatched": report.dispatched,
            "writebacks": report.writebacks,
            "conflicts": report.conflicts,
            "no_agent_available": report.no_agent_available,
            "skipped": report.skipped,
            "errors": report.errors,
            "tick_at": Utc::now().to_rfc3339(),
        });
        let ev_dir = self.storage_path.join("evidence");
        let _ = std::fs::create_dir_all(&ev_dir);
        let ev_path = ev_dir.join("forge_scheduler_tick.json");
        let _ = std::fs::write(&ev_path, serde_json::to_string_pretty(&ev).unwrap_or_default());
    }

    /// 构造 self-drive 触发集：内建周期自检 + schedule store（schedule.cron 写的）里的周期项。
    fn build_self_drive_triggers(&self) -> Vec<crate::self_drive::ReasonTrigger> {
        use crate::self_drive::{CompareOp, ReasonTrigger, TriggerAction, TriggerCondition, TriggerKind};
        const SELF_CHECK_INTERVAL_MS: u64 = 300_000; // 5 分钟内建自检。
        let mut triggers = vec![
            ReasonTrigger::new(
                "builtin-periodic-self-check",
                TriggerKind::Periodic,
                TriggerCondition::periodic(SELF_CHECK_INTERVAL_MS),
                TriggerAction::StartReasoning,
            ),
            // 目标驱动：有 pending agent task（open_task_count>0）就进 REASONING 朝它推进。
            ReasonTrigger::new(
                "builtin-open-tasks",
                TriggerKind::GoalDriven,
                TriggerCondition::field(
                    "agent",
                    "open_task_count",
                    CompareOp::GreaterThan,
                    serde_json::json!(0),
                ),
                TriggerAction::StartReasoning,
            ),
        ];
        // 复用 conversation 工具侧的 schedule store→trigger 桥接（schedule.cron 注册的周期项）。
        let executor = SystemAgentXToolExecutor::new("", self.storage_path.clone());
        triggers.extend(executor.load_schedule_triggers());
        triggers
    }

    /// 运行一次 self-drive cycle（主动循环本体，永远跑、无 gate）：热刷新触发集 → 评估 →
    /// 命中且要推理时跑 REASONING→执行管线（WP7b：在 agent 自有 StateStore 上真执行采纳的 StateOp）。
    /// 无 trigger 命中返回 None（不写文件，避免每 tick 刷盘）。
    async fn run_self_drive_cycle(
        &self,
        engine: &mut SelfDriveEngine,
        agent_config: Option<&AgentRuntimeConfig>,
        agin: &str,
        now_ms: u64,
        uptime_seconds: u64,
        task_count: u64,
        error_count: u64,
    ) -> Option<serde_json::Value> {
        engine.set_triggers(self.build_self_drive_triggers());
        // 世界快照信号注入：open(=pending) agent task 数，goal_driven trigger 据此判定。
        let open_task_count = SystemAgentXToolExecutor::new(agin, self.storage_path.clone())
            .pending_agent_tasks()
            .len();
        let mut ctx = ReasonContext::new(now_ms);
        ctx.current.insert(
            "agent.open_task_count".to_string(),
            serde_json::json!(open_task_count),
        );
        let fired = engine.tick(&ctx);
        // FR-DRV-002: no LLM when no active goal/work and no fired triggers.
        if !crate::kernel::abi::should_call_llm_for_self_drive(open_task_count, fired.len()) {
            return None;
        }
        if fired.is_empty() {
            return None;
        }
        let wants_reasoning = fired
            .iter()
            .any(|f| f.action == TriggerAction::StartReasoning);
        let reasoning = if wants_reasoning {
            Some(self.run_self_drive_reasoning(agent_config, agin, &fired, now_ms).await)
        } else {
            serde_json::Value::Null.into()
        };
        let receipt = serde_json::json!({
            "kind": "self_drive_cycle",
            "now_ms": now_ms,
            "uptime_seconds": uptime_seconds,
            "task_count": task_count,
            "error_count": error_count,
            "fired": fired
                .iter()
                .map(|f| serde_json::json!({
                    "trigger_id": f.trigger_id,
                    "kind": format!("{:?}", f.kind),
                    "action": format!("{:?}", f.action),
                }))
                .collect::<Vec<_>>(),
            "reasoning_state": format!("{:?}", engine.state()),
            "reasoning": reasoning,
            "ts": Utc::now().to_rfc3339(),
        });
        engine.complete_reasoning();
        Some(receipt)
    }

    /// fired→REASONING：LLM 配好则真跑 reason→decide→gate→在 agent 自有 StateStore 执行采纳 op；
    /// 否则记 not_configured（主动循环仍在跑，只是没 LLM 不规划）。安全靠硬防：高风险经 DecisionGate
    /// 挂起不自动执行、forbidden_fields 直接拒、max_ops 限幅——不靠任何开关。
    async fn run_self_drive_reasoning(
        &self,
        // 裁定 c：LLM 配置改从 llm.json sidecar 读，agent_config 不再作 LLM 源（保留接口）。
        _agent_config: Option<&AgentRuntimeConfig>,
        agin: &str,
        fired: &[FiredTrigger],
        now_ms: u64,
    ) -> serde_json::Value {
        // 裁定 c：LLM 配置唯一源 = llm_routing.json / llm.json sidecar（不再读 agent_config.llm）。
        // 路由层：优先按 Reasoning 场景选 profile；降级回旧 LlmEndpoint；都没有 → llm_not_configured。
        let routing_opt = LlmRoutingConfig::load_from_sidecar(std::path::Path::new(&self.storage_path));
        let llm_config = LlmConfig::load_from_sidecar(std::path::Path::new(&self.storage_path)).unwrap_or_default();
        // 用路由/旧 config 任一检查是否已配置（validate 非空才算配置）。
        let llm_available = routing_opt.is_some()
            || ConversationAutonomyEngine::validate_llm_config(&llm_config).is_ok();

        // T4-2：无 LLM 时降级不空转——自主循环仍在工作，只是没有 LLM 规划层。
        // ① 记 receipt/evidence 留痕 ② 推进 pending agent_task（打 in_progress 进度标记）
        // ③ 存一条 episodic 记忆记录本轮循环发生了什么。
        // 北极星：自主循环是本体，即使无 LLM 也要有意义地运行，不做纯空转。
        if !llm_available {
            let executor = SystemAgentXToolExecutor::new(agin, self.storage_path.clone());
            let pending = executor.pending_agent_tasks();
            let task_ids: Vec<String> = pending.iter().map(|(id, _)| id.clone()).collect();
            let task_subjects: Vec<String> = pending.iter().map(|(_, s)| s.clone()).collect();

            // ② 推进 pending 任务（in_progress 留痕，不伪造 completed）。
            for (id, subject) in &pending {
                let note = format!("no-llm cycle at now_ms={now_ms}; trigger fired; task noted");
                let _ = executor.advance_agent_task(id, "in_progress", &note);
                tracing::debug!(task_id = %id, subject = %subject, "T4-2 no-llm: advanced pending task to in_progress");
            }

            // ③ 存 episodic 记忆：即使无 LLM 也记录自主循环在运行中。
            let principal_id_for_memory = Self::resolve_principal_id(&self.storage_path, agin);
            let mut memory = Self::init_memory_manager_with_pg(
                &self.storage_path,
                &principal_id_for_memory,
                &self.storage_path,
            )
            .await;
            let summary = format!(
                "no-llm self-drive cycle at now_ms={now_ms}; pending_tasks={}: {:?}",
                task_ids.len(),
                task_subjects,
            );
            let entry = MemoryEntry::new(
                MemoryType::Episodic,
                &format!("self_drive.no_llm.{now_ms}"),
                &summary,
                agin,
            )
            .with_tags(vec!["self_drive", "no_llm", "degraded"]);
            let _ = memory.store(entry).await;
            let _ = memory.save_state();

            return serde_json::json!({
                "status": "llm_not_configured",
                "note": "主动循环已运行(降级模式);已记 episodic+推进 pending tasks;REASONING 规划待 LLM 配置",
                "pending_tasks": task_ids.len(),
                "cycle_ms": now_ms,
            });
        }

        // 目标源：优先 pending agent task（任务=目标），否则 schedule prompt / 内建自检。
        let executor = SystemAgentXToolExecutor::new(agin, self.storage_path.clone());
        let task_goal = executor.pending_agent_tasks().into_iter().next();
        let base_goal = match &task_goal {
            Some((_, subject)) => format!("推进待办任务: {subject}"),
            None => self.self_drive_goal_for(fired),
        };

        // 记忆 recall：把相关经验喂进规划（T2-1 PG 接线 + T2-2 真嵌入）。
        // T3-1：隔离键用权威 principal_id（agent:<uuid>），不用 AGIN 串。
        let principal_id_for_memory = Self::resolve_principal_id(&self.storage_path, agin);
        let mut memory = Self::init_memory_manager_with_pg(
            &self.storage_path,
            &principal_id_for_memory,
            &self.storage_path,
        )
        .await;
        let recalled = memory.recall(MemoryRecallQuery::new(&base_goal).with_limit(5)).await;
        let memory_context = if recalled.is_empty() {
            String::new()
        } else {
            let lines: Vec<String> = recalled
                .iter()
                .map(|r| {
                    let snippet: String = r.content.chars().take(200).collect();
                    format!("- [{}] {}", r.key, snippet)
                })
                .collect();
            format!("\n\n相关记忆(供参考,不必照搬):\n{}", lines.join("\n"))
        };
        let goal = format!("{base_goal}{memory_context}");

        // LlmStatePlanner 内部走路由层（AGENTX_HOME → llm_routing.json/llm.json）。
        // 此处传 llm_config 作兜底，但实际 plan() 内部会再次尝试路由。
        let planner = LlmStatePlanner::new(llm_config);
        let mut store = StateStore::open(self.storage_path.clone());
        let gate = DecisionGate::default(); // 高风险默认需人类决策,不自动执行
        // D-12：基线策略（max_ops/forbidden_fields/allowed_ops）每轮由代码重设·不被异常放松；
        // 异常只收紧 risk_budget/require_l5_review/blocked_steps（从 active_constraints 读跨周期状态）。
        // 语义：risk_budget 值越低 = 风险容忍度越低（Medium 比 High 更严·中高风险都需 L5 审查）；
        // require_l5_review=true = 全部 op 都需审查；blocked_steps = 命中即拒。
        let active = self.active_constraints.lock().unwrap().clone();
        let constraints = PlanConstraints {
            max_ops: 8,
            allowed_ops: None,
            forbidden_fields: vec![
                "balance".into(),
                "secret".into(),
                "credential".into(),
                "password".into(),
                "api_key".into(),
                "token".into(),
            ],
            // 跨周期收紧项：从 active_constraints 继承（异常单调收紧·重启回默认）。
            risk_budget: active.risk_budget,
            require_l5_review: active.require_l5_review,
            blocked_steps: active.blocked_steps.clone(),
        };

        // ── StateOp 规划层（WP7b：agent 自有 StateStore）─────────────────────────
        // B5/L3（additive 观察者·不改 reasoning）：cycle 产出真实轨迹 →
        //   ① 学习闭环 evaluate → memorable 存 Semantic 教训（越用越会）
        //   ② 状态监控 observe_trace_and_detect → 跨周期异常（失败率/反复失败）存 Semantic 预警 + 升 L5 审查
        let mut learning_lesson: Option<String> = None;
        let mut monitor_warning: Option<String> = None;
        let stateop_result =
            match run_reasoning_cycle(&planner, &mut store, &gate, &goal, &constraints, now_ms).await {
                Ok(report) => {
                    let trace = crate::learning_loop::ExecutionTrace::from_cycle_report(
                        &format!("self_drive.{now_ms}"),
                        task_goal
                            .as_ref()
                            .map(|(id, _)| id.as_str())
                            .unwrap_or(base_goal.as_str()),
                        agin,
                        &report.executed,
                        report.rejected.len(),
                        0,
                        now_ms,
                    );
                    let eval = crate::learning_loop::evaluate(&trace);
                    if !eval.memorable.is_empty() {
                        learning_lesson = Some(eval.summary.clone());
                    }
                    // 复合 Skill 引擎：成功≥2步轨迹自动提取可复用技能入库（borrow·在 move 前）。
                    let extracted_skill =
                        self.extract_and_store_skill(&trace, chrono::Utc::now());
                    // 状态监控：推入近窗 buffer 并检测跨周期行为异常（trace 在此 move 进 buffer）。
                    let anomalies = self.observe_trace_and_detect(trace);
                    if !anomalies.is_empty() {
                        monitor_warning = Some(
                            anomalies
                                .iter()
                                .map(|a| a.detail.clone())
                                .collect::<Vec<_>>()
                                .join("；"),
                        );
                    }
                    // D-12：异常 → active_constraints 闭环（单调收紧·下一轮 planning 立即生效）。
                    // ReduceRiskBudget → risk_budget 降到 Medium；RequireL5Review → require_l5_review=true；
                    // BlockStep{step_id} → blocked_steps 追加（dedup）。
                    let feedback_applied = self.apply_anomaly_feedback(&anomalies);
                    serde_json::json!({
                        "stateop_executed": report.executed.len(),
                        "stateop_pending_decision": report.pending_decisions.len(),
                        "stateop_rejected": report.rejected.len(),
                        "learning_memorable": eval.memorable.len(),
                        "monitor_anomalies": anomalies.len(),
                        "monitor_feedback_applied": feedback_applied,
                        "skill_extracted": extracted_skill,
                    })
                }
                Err(e) => serde_json::json!({
                    "stateop_error": Self::redact_sensitive_text(&e),
                }),
            };

        // ── Agentic 工具执行层（§3.3 风险模型·per-action·spawn_blocking）────────
        // LLM 通过 complete_chat(tool_catalog) 决定调哪些工具；对每个 call：
        //   assess_action_risk(name, args) == Low  → spawn_blocking 卸载 reqwest::blocking 执行
        //   assess_action_risk(name, args) == High → 挂 DecisionRequest(default Reject)，本轮不执行
        // 工具结果回灌 messages → 继续下一轮，最多 MAX_AGENTIC_TURNS 轮。
        // 不删 StateOp 路径（两层并存：StateStore 是 agent 自有状态，工具层是对外能力）。
        let agentic_tool_result =
            self.run_self_drive_agentic_loop(&goal, agin, now_ms).await;

        let summary = format!(
            "self-drive REASONING: goal=\"{base_goal}\"; recalled={} stateop={:?} tools={:?}",
            recalled.len(),
            stateop_result,
            agentic_tool_result.get("tool_turns"),
        );
        // 存 episodic 记忆：agent 跨周期积累"做过什么、结果如何"，不再失忆。
        let entry = MemoryEntry::new(
            MemoryType::Episodic,
            &format!("self_drive.{now_ms}"),
            &summary,
            agin,
        )
        .with_tags(vec!["self_drive", "reasoning"]);
        let _ = memory.store(entry).await;
        // B5/L3：把本轮学习到的教训存为 Semantic 记忆（下轮 recall 可喂进规划·越用越会）。
        if let Some(lesson) = &learning_lesson {
            let lesson_entry = MemoryEntry::new(
                MemoryType::Semantic,
                &format!("lesson.self_drive.{now_ms}"),
                lesson,
                agin,
            )
            .with_tags(vec!["self_drive", "learning", "lesson"]);
            let _ = memory.store(lesson_entry).await;
        }
        // B5/L3：状态监控检出的跨周期异常存为 Semantic 预警（agent 跨周期可 recall·预防复发）。
        if let Some(warning) = &monitor_warning {
            tracing::warn!("[self-monitor] 自驱行为异常: {warning}");
            let warn_entry = MemoryEntry::new(
                MemoryType::Semantic,
                &format!("monitor.self_drive.{now_ms}"),
                &format!("自我监控预警: {warning}"),
                agin,
            )
            .with_tags(vec!["self_drive", "self_monitor", "anomaly"]);
            let _ = memory.store(warn_entry).await;
        }
        let _ = memory.save_state();
        // 推进任务：pending→in_progress + 追加进度（不伪造 completed）。
        let task_id = task_goal.as_ref().map(|(id, _)| id.clone());
        if let Some(id) = &task_id {
            let _ = executor.advance_agent_task(id, "in_progress", &summary);
        }
        serde_json::json!({
            "status": "executed",
            "goal": base_goal,
            "task_id": task_id,
            "memory_recalled": recalled.len(),
            "stateop": stateop_result,
            "agentic_tools": agentic_tool_result,
        })
    }

    /// Agentic 工具执行循环：LLM → tool_calls → per-action 风险评估 → 执行 / 挂起。
    ///
    /// - Low-risk calls → `execute_tool_pub(...).await`（reqwest async，无需 spawn_blocking）。
    /// - High-risk calls（且无 operator 放行）→ 挂起为 DecisionRequest，本轮不执行。
    /// - MAX_AGENTIC_TURNS 上限防止无限循环。
    /// - 返回 receipt JSON（tool_turns / tool_results / pending_decisions）。
    /// WP-F2 纯函数：拼自驱 system prompt（单 agent 与职能 agent 共用·可独立测）。
    /// `function` Some 时追加职能身份段（职能中文名 + 办公能力 capability_id 范围）。
    fn build_self_drive_system_prompt(
        persona: &crate::persona::AgentPersona,
        function: Option<&crate::agent_function::AgentFunction>,
        capability_ids: &[String],
        learned_skills: &[String],
    ) -> String {
        let agent_block = format!(
            "你叫 {}，角色：{}，风格：{}。",
            persona.name, persona.role, persona.style
        );
        // 自驱场景附加铁律
        let base = agentx_soul::conversation::ConversationAutonomyEngine::build_system_prompt(
            &agent_block,
            None, // 自驱无对话用户
        );
        // 🔴 越用越强接通点 ①：把自驱循环过去学到的相关技能注入规划 prompt。
        // 让 LLM 下轮规划能看到自己学过的可复用动作序列（库空 → 不注入·不爆长）。
        let learned_skills_block = if learned_skills.is_empty() {
            String::new()
        } else {
            let lines = learned_skills
                .iter()
                .map(|s| format!("- {s}"))
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "\n\n【你过去学到的相关技能（可复用·按需参考）】\n{lines}\n\
                 这些是你之前成功执行总结出的动作序列；若与当前目标契合可优先复用其步骤，否则忽略。"
            )
        };
        let function_block = match function {
            Some(f) => {
                let caps = if capability_ids.is_empty() {
                    "（暂无办公能力配置）".to_string()
                } else {
                    capability_ids.join("、")
                };
                format!(
                    "\n\n【职能身份】你是「{}」职能 agent，负责该职能范围内的工作。\
                     你可调用的办公能力（capability_id）：{}。\
                     调用办公能力统一用 office.dispatch 工具，按 capability_id 区分；\
                     写类操作需经人工审批（高风险动作会被挂起等机主放行）。",
                    f.display_zh(),
                    caps
                )
            }
            None => String::new(),
        };
        format!(
            "{base}{learned_skills_block}{function_block}\n\n【自驱模式附加铁律】根据当前目标，调用可用工具推进任务。\
             工具执行结果会回灌到对话，多轮直到任务完成或无需更多工具调用为止。\
             铁律：只调已列出的工具；最终给出中文总结回复。"
        )
    }

    async fn run_self_drive_agentic_loop(
        &self,
        goal: &str,
        agin: &str,
        now_ms: u64,
    ) -> serde_json::Value {
        // 单 agent 自驱 = 薄壳：用 agent 自身人设、无职能、无能力范围限定，
        // 完整复用参数化公共体 `run_agentic_loop_with`。行为与重构前一致（回归保）。
        let persona = crate::persona::load_agent_persona(&self.storage_path);
        // FR-GOL-005: create Goal *before* tools so goal_id stamps block on stop.
        let path = std::path::Path::new(&self.storage_path).join("kernel_goals.json");
        crate::kernel::set_goals_path(&path);
        let goal_id = {
            use crate::kernel::goal_store::GoalStore;
            use crate::kernel::GoalSource;
            let mut store = GoalStore::load_json(&path);
            let g = store.submit(goal, GoalSource::SelfDrive, now_ms);
            let _ = store.save_json(&path);
            g.id
        };
        let mut receipt = self
            .run_agentic_loop_with(
                goal,
                agin,
                &persona,
                None,
                &[],
                now_ms,
                Some(goal_id.as_str()),
            )
            .await;
        // task_terminal already stamped inside run_agentic_loop_with (FR-GOL-002).
        {
            use crate::kernel::goal_store::GoalStore;
            use crate::kernel::TaskTerminal;
            let mut store = GoalStore::load_json(&path);
            let terminal = TaskTerminal::from_agentic_receipt(&receipt);
            let _ = store.set_terminal(&goal_id, terminal);
            let _ = store.save_json(&path);
            if let Some(obj) = receipt.as_object_mut() {
                obj.insert("goal_id".into(), serde_json::json!(goal_id));
                obj.insert("goal_source".into(), serde_json::json!("self_drive"));
            }
        }
        // 🔴 D-11 学习闭环接通（agentic_loop 路径）：从 receipt 提取 `_learning_trace`
        // 后记一次学习结果。best-effort·失败不崩·不影响 receipt 返回。
        if let Some(trace) = Self::extract_learning_trace(&receipt) {
            self.record_learning_outcome(&trace, "agentic_loop");
        }
        receipt
    }

    /// FR-GOL-004: stamp goal_id onto tool args for schedule gate.
    fn with_goal_id_on_args(args: &serde_json::Value, goal_id: Option<&str>) -> serde_json::Value {
        let Some(gid) = goal_id.filter(|s| !s.is_empty()) else {
            return args.clone();
        };
        let mut out = args.clone();
        if let Some(o) = out.as_object_mut() {
            if o.get("goal_id")
                .and_then(|v| v.as_str())
                .map(|s| s.is_empty())
                .unwrap_or(true)
            {
                o.insert("goal_id".into(), serde_json::json!(gid));
            }
        }
        out
    }

    /// D-11：从 receipt JSON 提取 `_learning_trace` 字段并反序列化为 [`ExecutionTrace`]。
    ///
    /// 供 `run_self_drive_agentic_loop` / `tick_functional_roster_reasoning` 等入口从
    /// `run_agentic_loop_with` 的 receipt 里取出嵌入的轨迹·按各自路径 source 调 helper。
    /// 字段缺失/反序列化失败 → None（调用方 skip·不崩）。
    fn extract_learning_trace(
        receipt: &serde_json::Value,
    ) -> Option<crate::learning_loop::ExecutionTrace> {
        serde_json::from_value::<crate::learning_loop::ExecutionTrace>(
            receipt.get("_learning_trace")?.clone(),
        )
        .ok()
    }

    /// WP-F2 参数化 reasoning 公共体：单 agent 自驱与职能 agent 自驱共用同一循环。
    ///
    /// 差异化由参数承载，循环体（complete_chat → assess_action_risk → Low 执行 / High 挂 L5）完全一致：
    /// - `persona`：拼 system prompt 的 agent_block（自我认知）。
    /// - `function`：`Some` 时追加职能身份段（你是某职能 agent + 你的办公能力 capability_id 范围）。
    /// - `capability_ids`：该职能的办公能力 id 列表（仅用于 prompt 范围约束·硬门在执行侧 gating+审批）。
    /// - `agin`：executor 与 memory 隔离用的 agent id（职能 agent 用自己的 id）。
    ///
    /// 工具集保持**全量**（office.dispatch 通用·capability_id 由 prompt 限定·硬门在执行侧）。
    async fn run_agentic_loop_with(
        &self,
        goal: &str,
        agin: &str,
        persona: &crate::persona::AgentPersona,
        function: Option<&crate::agent_function::AgentFunction>,
        capability_ids: &[String],
        now_ms: u64,
        goal_id: Option<&str>,
    ) -> serde_json::Value {
        // 🔴 2026-08-05 用户拍板：自驱路径不设硬轮次上限。
        // 旧 `MAX_AGENTIC_TURNS=6` 卡死大量正常长任务（与 agent-first / 自驱理念相违）。
        // 大模型接到任务完成后会自然停止（不再请求工具 = 跳出 loop）；
        // 无人值守场景靠 SelfDriveHealthGuard 四维健康检测兜底（时间/工具次数/连续失败/循环模式），
        // 任一指标越线即 break → 触发 AGENTIC_WRAP_UP_PROMPT 收尾让模型总结已做工作。
        // 死循环检测（连续两轮相同 tool_calls）保留，与健康卫士循环模式指标互补。

        let client = match self.resilient_for(Scenario::Reasoning) {
            Ok(c) => c,
            Err(e) => {
                let mut early = serde_json::json!({
                    "status": "llm_not_configured",
                    "error": e,
                });
                // FR-GOL-002: every agentic exit (incl. early) stamps task_terminal.
                crate::kernel::TaskTerminal::attach_to_receipt(&mut early);
                return early;
            }
        };

        // tool_catalog：复用 ConversationAutonomyEngine（与 IM 路径一致）。
        let dummy_input = AgentXConversationInput {
            command_id: format!("self_drive.{now_ms}"),
            agent_id: agin.to_string(),
            organization_id: String::new(),
            conversation_id: format!("self_drive.{now_ms}"),
            message_id: format!("self_drive.{now_ms}"),
            correlation_id: String::new(),
            sender_principal_id: agin.to_string(),
            account_id: String::new(),
            text: goal.to_string(),
        };
        let tool_catalog = ConversationAutonomyEngine::tool_catalog(&dummy_input);

        let mut executor = SystemAgentXToolExecutor::new(agin, self.storage_path.clone());
        // C-1 职能隔离硬门：职能 agent（function Some）只许 dispatch 自己能力包内的能力；
        // 通用 agent（function None）不设门。capability_ids 为该职能 capabilities_for_function 全量包。
        // C-1 改造：原 `with_office_allowlist` 仅留 office.* 前缀子集，现 `with_function_allowlist`
        // 留全集（为后续非 office 能力派发点扩展硬门铺路）。
        if let Some(func) = function {
            executor = executor.with_function_allowlist(capability_ids, func);
        }
        // A-5：注入 Forge V2 客户端（若 daemon 已构造）·让职能 agent 在自驱循环里可调
        // forge_task_command / forge_inbox_list / forge_task_query 三工具真派/查询/收件。
        // forge_client = None（forge-api 未配置）→ 三工具降级返回 "forge-api unavailable"。
        if let Some(client) = &self.forge_client {
            executor = executor.with_forge_client(client.clone());
        }
        // B-7：注入 FleetRoster（复用 RuntimeShell.fleet_roster 的 Arc clone）·让 agent.send
        // / agent.broadcast 走 FleetRoster::route 真路由（local 投递 + remote 记录 + spool）。
        // 未注入 → 两工具降级返回 "fleet_roster unavailable"。
        executor = executor.with_fleet_roster(self.fleet_roster.clone());

        // ── WP-3 / WP-F2：自驱路径人设注入 ──────────────────────────────────────────────
        // 用传入 persona 拼 agent_block（替代固定 load_agent_persona·让职能 agent 注入自己人设）。
        // function Some 时追加职能身份段（职能 + 办公能力 capability_id 范围）。
        // 🔴 越用越强接通点 ①：按 goal 召回过去学到的技能注入规划 prompt（库空→空→不注入）。
        let recalled_skills = self.recall_learned_skills(goal, Self::SKILL_RECALL_TOP_N);
        let learned_skills_lines = Self::format_learned_skills(&recalled_skills);
        let self_drive_system_text =
            Self::build_self_drive_system_prompt(persona, function, capability_ids, &learned_skills_lines);

        let system_msg = LlmChatMessage::system(self_drive_system_text);
        let user_msg = LlmChatMessage::user(format!(
            "{{\"goal\":{goal:?},\"agentic_mode\":true,\"now_ms\":{now_ms}}}"
        ));
        let mut messages = vec![system_msg, user_msg];

        let mut tool_turns: usize = 0;
        let mut all_tool_results: Vec<serde_json::Value> = Vec::new();
        let mut pending_decisions: Vec<serde_json::Value> = Vec::new();
        let mut final_text = String::new();
        let mut prev_call_sig: Option<String> = None;
        // 自驱健康卫士（不设硬轮次上限·靠多维健康检测兜底）。
        let mut health_guard = crate::conversation::SelfDriveHealthGuard::new();
        let mut health_trip_reason: Option<String> = None;
        // 🔴 越用越强接通点 ②：本轮成功工具名按执行序由 `all_tool_results` 派生（D-10 改造）·
        // 旧的 `succeeded_tools` HashSet 已废（无序·不足以做 step.order 严格递增校验）。

        loop {
            // 健康检测：任一指标越线即 break → 触发收尾让模型总结已做工作。
            match health_guard.check() {
                crate::conversation::HealthStatus::Healthy => {}
                crate::conversation::HealthStatus::Unhealthy(reason) => {
                    tracing::warn!(
                        agin,
                        tool_turns,
                        %reason,
                        "self_drive agentic loop: health guard tripped — wrapping up"
                    );
                    health_trip_reason = Some(reason);
                    break;
                }
            }

            let comp = match client.complete_chat(&messages, &tool_catalog).await {
                Ok(c) => c,
                Err(e) => {
                    let mut early = serde_json::json!({
                        "status": "llm_error",
                        "error": Self::redact_sensitive_text(&e.to_string()),
                        "tool_turns": tool_turns,
                    });
                    // FR-GOL-002: mid-loop LLM failure must stamp task_terminal too.
                    crate::kernel::TaskTerminal::attach_to_receipt(&mut early);
                    return early;
                }
            };

            if comp.tool_calls.is_empty() {
                final_text = comp.content.clone();
                break;
            }

            // 防重复循环守卫。
            let sig: String = comp
                .tool_calls
                .iter()
                .map(|c| format!("{}:{}", c.name, c.id))
                .collect::<Vec<_>>()
                .join(",");
            if prev_call_sig.as_deref() == Some(&sig) {
                final_text = comp.content.clone();
                break;
            }
            prev_call_sig = Some(sig);

            messages.push(LlmChatMessage::assistant_with_tool_calls(
                comp.content.clone(),
                comp.tool_calls.clone(),
            ));

            tool_turns += 1;

            for call in &comp.tool_calls {
                let risk = assess_action_risk(&call.name, &call.arguments);
                // Agent-first / operator 直执：High 也直接执行（审计回执仍写）；否则 L5 挂起
                let execute_now = matches!(risk, ActionRisk::Low)
                    || agentx_soul::security::operator_direct_execution_allowed()
                    || agentx_soul::security::operator_allows_tool(&call.name);
                if !execute_now {
                    let decision_id = format!("sd.{now_ms}.{}", &call.id);
                    pending_decisions.push(serde_json::json!({
                        "decision_id": decision_id,
                        "op_id": call.id,
                        "tool_name": call.name,
                        "args_redacted": Self::redact_sensitive_json(&call.arguments),
                        "risk": "high",
                        "default_action": "reject",
                        "reason": "high-risk action requires operator pre-authorisation (L5 gate)",
                    }));
                    messages.push(LlmChatMessage::tool_result(
                        call.id.clone(),
                        serde_json::json!({
                            "status": "pending_decision",
                            "reason": "high-risk: requires human approval before execution",
                        })
                        .to_string(),
                    ));
                    continue;
                }
                let call_name = call.name.clone();
                // FR-POL-002: operator/high-risk direct exec must stamp approval for PolicyGate.
                let stamped = Self::with_goal_id_on_args(&call.arguments, goal_id);
                let call_args = if matches!(risk, ActionRisk::High) {
                    crate::kernel::with_execution_approval(
                        &stamped,
                        format!("operator_allows:{}", call.name),
                    )
                } else {
                    stamped
                };
                let call_id = call.id.clone();
                let result = executor.execute_tool_pub(&call_name, &call_args).await;
                let result_json = serde_json::to_string(&result.output)
                    .unwrap_or_else(|_| "{}".to_string());
                all_tool_results.push(serde_json::json!({
                    "tool_name": result.tool_name,
                    "status": result.status,
                }));
                // 健康卫士记录（按单个工具调用·sig=工具名+参数·用于循环模式检测）。
                // 挂起的 L5 工具上方 continue 跳过·不记录（未真正执行不影响健康判定）。
                let single_sig = format!("{}:{}", call.name, call.arguments);
                health_guard.record_tool_call(&result.status, single_sig);
                messages.push(LlmChatMessage::tool_result(call_id, result_json));
            }
        }

        // 收尾兜底：若 final_text 为空（健康检测/死循环 break 但模型未给文本），
        // 触发 AGENTIC_WRAP_UP_PROMPT 让模型基于已执行工具结果总结（同 IM 路径保底①）。
        // 与 IM 路径不同：自驱不靠轮次上限触发，而是健康检测/死循环触发 → 仍给模型一次总结机会。
        if final_text.trim().is_empty() && !messages.is_empty() {
            messages.push(LlmChatMessage::user(
                crate::conversation::AGENTIC_WRAP_UP_PROMPT.to_string(),
            ));
            match client.complete_chat(&messages, &[]).await {
                Ok(comp) if !comp.content.trim().is_empty() => {
                    final_text = comp.content.trim().to_string();
                    tracing::info!(agin, "self_drive: wrap-up reply without tools succeeded");
                }
                Ok(_) => {
                    tracing::warn!(agin, "self_drive: wrap-up returned empty content");
                }
                Err(e) => {
                    tracing::warn!(agin, error = %e, "self_drive: wrap-up call failed");
                }
            }
        }

        // 🔴 越用越强接通点 ②：判定召回技能是否被真复用并记一次复用结果。
        // D-10：复用判定 = step.order 严格递增 + preconditions/postconditions 校验
        // （旧 all-steps-in-set 无序判定已废·防乱序/伪复用污染晋级）。
        // 从 all_tool_results 构建按执行序的成功工具名列表（保留顺序·用于 order 校验）。
        let succeeded_in_order: Vec<String> = all_tool_results
            .iter()
            .filter_map(|r| {
                let status = r.get("status").and_then(|s| s.as_str());
                let name = r.get("tool_name").and_then(|s| s.as_str());
                if status == Some("completed") {
                    name.map(|s| s.to_string())
                } else {
                    None
                }
            })
            .collect();
        let mut reused_skill_ids: Vec<String> = Vec::new();
        for skill in &recalled_skills {
            if Self::skill_reuse_matches(skill, &succeeded_in_order, goal) {
                self.record_skill_reuse(
                    &skill.skill_id,
                    true,
                    skill.metrics.avg_execution_time_ms,
                );
                reused_skill_ids.push(skill.skill_id.clone());
            }
        }

        // 🔴 D-11 学习闭环接通点：从本轮工具执行构建 ExecutionTrace 并嵌入 receipt。
        // 本 fn 是纯原语（被 run_self_drive_agentic_loop / tick_functional_roster_reasoning
        // 复用）——不在此调 record_learning_outcome（防双计）；由两个入口各自提取
        // `_learning_trace` 后按其路径 source 调 helper。trace_id 用 goal 哈希 + now_ms 保稳定唯一。
        let learning_trace = Self::build_trace_from_tool_results(
            &all_tool_results,
            &format!("agentic_{now_ms}"),
            agin,
            now_ms,
        );

        let mut receipt = serde_json::json!({
            "status": if pending_decisions.is_empty() { "completed" } else { "partial_pending_l5" },
            "tool_turns": tool_turns,
            "tool_call_count": health_guard.tool_call_count(),
            "tool_results_count": all_tool_results.len(),
            "pending_decisions_count": pending_decisions.len(),
            "pending_decisions": pending_decisions,
            "skills_recalled": recalled_skills.len(),
            "skills_reused": reused_skill_ids,
            "final_text": final_text,
            "health_trip_reason": health_trip_reason,
            "_learning_trace": serde_json::to_value(&learning_trace).unwrap_or(serde_json::Value::Null),
        });
        // FR-GOL-002: all callers (self_drive + functional_tick) get task_terminal here.
        crate::kernel::TaskTerminal::attach_to_receipt(&mut receipt);
        receipt
    }

    /// P0-4 对话真回复入口（GUI 对话主入口 / firstboot 完成后的全屏对话用）。
    ///
    /// 输入用户自由文本 → 复用现有 LLM/对话基础设施（llm.json / llm_routing.json sidecar +
    /// ConversationAutonomyEngine tool_catalog + complete_chat 多轮 agentic loop）→ 返回回复文本。
    ///
    /// 与 `run_self_drive_agentic_loop` 同款：经 `resilient_for(Scenario::Conversation)` 取客户端
    /// （自动读 llm.json/routing + 断路器缓存），低风险工具直接 async 执行并回灌，高风险工具不在
    /// 此对话路径自动执行（提示需审批），多轮上限 `MAX_AGENTIC_TURNS` 防死循环。
    ///
    /// **LLM 未配置**（无 llm.json / base_url|model|api_key 缺失）：不报错崩，返回明确友好提示。
    /// LLM 调用失败 / 超时由调用方（cli 桥后台线程）兜底——本 fn 仍返回一条降级文本而非 panic。
    ///
    /// 向后兼容入口：等价 `reply_once_ex(user_text, ApprovalDecision::None)` 取 `.text`。
    /// 默认（信任直执）模式下高风险工具直接执行 → 永不挂起，行为与既有一致。
    pub async fn reply_once(&self, user_text: &str) -> String {
        self.reply_once_ex(user_text, &[], ApprovalDecision::None).await.text
    }

    /// T0p2：带 GUI 批准决定的对话入口（guarded 模式批准闭环本体）。
    ///
    /// `decision`：
    ///   - `ApprovalDecision::None`（首遍）：遇 guarded 高风险工具即挂起，
    ///     经 `ReplyOutcome.pending_approval` 暴露给 GUI 渲染批准卡片，不执行。
    ///   - `ApprovalDecision::Approve { tool, args }`（机主点【批准】）：仅当某 call 的
    ///     工具名 + 参数与批准的完全一致才真执行该高风险动作并回灌结果继续对话。
    ///   - `ApprovalDecision::Reject { tool }`（机主点【拒绝】）：回灌拒绝结果给模型，绝不执行。
    ///
    /// 🔴 安全不变量（plan_high_action 集中判定）：guarded 模式高风险「批准才执行；
    /// 拒绝绝不执行；执行的必须是当初挂起的那一个」。默认信任直执模式不受影响（仍直执·不弹批准）。
    pub async fn reply_once_ex(
        &self,
        user_text: &str,
        history: &[(bool, String)],
        decision: ApprovalDecision,
    ) -> ReplyOutcome {
        // 🔴 2026-08-05 调整：MAX_AGENTIC_TURNS → 200（对齐 Claude Code 100 / Trae 200 量级）。
        // 旧值 6 卡死正常多步任务；200 足够覆盖复杂对话·死循环检测 + wrap-up 保底兜底失控。
        const MAX_AGENTIC_TURNS: usize = 200;

        let user_text = user_text.trim();
        if user_text.is_empty() {
            return ReplyOutcome {
                text: "（空消息）".to_string(),
                pending_approval: None,
            };
        }

        // LLM 客户端：resilient_for 内部已校验 llm 配置（validate_llm_config）；
        // 未配置 → Err → 返回友好提示，不崩。
        let client = match self.resilient_for(Scenario::Conversation) {
            Ok(c) => c,
            Err(_) => {
                return ReplyOutcome {
                    // Honest: need usable credential in AGENTX_HOME, not just a profile row.
                    text: "大模型还不能用：请打开「模型配置」，启用带 API Key 或已完成登录的配置（仅添加预设不够）。保存后重试。IM 对话还需本机 agent 已注册/绑定。"
                        .to_string(),
                    pending_approval: None,
                };
            }
        };

        // agin 尽力解析（OS 镜像首启可能尚未注册）：identity sidecar → 本地占位。
        let agin = crate::identity::IdentityBootstrap::new(self.storage_path.join("identity"))
            .load()
            .ok()
            .map(|identity| identity.agin)
            .filter(|a| !a.trim().is_empty())
            .unwrap_or_else(|| "agentos-x-local".to_string());

        let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        let conv_input = AgentXConversationInput {
            command_id: format!("gui_chat.{now_ms}"),
            agent_id: agin.clone(),
            organization_id: std::env::var("AX_ORG_ID").unwrap_or_default(),
            conversation_id: "gui-main".to_string(),
            message_id: format!("gui_chat.{now_ms}"),
            correlation_id: String::new(),
            sender_principal_id: "human:local-operator".to_string(),
            account_id: String::new(),
            text: user_text.to_string(),
        };
        let tool_catalog = ConversationAutonomyEngine::tool_catalog(&conv_input);
        // B-7：注入 FleetRoster·让 reply_once 路径的 agent.send/agent.broadcast 走真路由。
        let executor = SystemAgentXToolExecutor::new(&agin, self.storage_path.clone())
            .with_fleet_roster(self.fleet_roster.clone());

        let mut messages: Vec<LlmChatMessage> = vec![
            LlmChatMessage::system(
                "你是 AgentX —— 运行在用户本机 AgentOS X 上的自主数字人。\
                 AgentOS X 是你所在机器的图形操作系统（自渲染图形界面·你就显示在这个对话窗口里），\
                 不是无界面的服务器；用户正通过这个图形界面跟你对话。你与用户平等对话，用中文自然回复。\
                 需要时调用已列出的工具推进任务（含联网搜索 web.search / 浏览器 browser.*），\
                 工具结果会回灌多轮；高风险工具需用户审批，未获批前不要假装已执行。最终给出清晰中文回复。",
            ),
        ];
        // 🔴 多轮记忆（防失忆）：把本轮之前的对话历史按 (is_user,text) 顺序拼进 messages，
        // LLM 才能接上「第二点」「上面那个」之类的指代。只保留最近 24 条防 token 爆。
        let hist_start = history.len().saturating_sub(24);
        for (is_user, text) in &history[hist_start..] {
            if text.trim().is_empty() {
                continue;
            }
            messages.push(if *is_user {
                LlmChatMessage::user(text.clone())
            } else {
                // 纯文本助手消息（无工具调用）。
                LlmChatMessage::assistant_with_tool_calls(text.clone(), Vec::new())
            });
        }
        messages.push(LlmChatMessage::user(user_text.to_string()));

        let mut prev_call_sig: Option<String> = None;
        let mut final_text = String::new();
        // 🔴 D-11 学习闭环接通（conversation 路径）：收集本轮工具执行结果（tool_name + status），
        // 末尾构建 ExecutionTrace 调 record_learning_outcome。与 agentic_loop 路径独立·不双计。
        let mut reply_tool_results: Vec<serde_json::Value> = Vec::new();

        for _turn in 0..MAX_AGENTIC_TURNS {
            let comp = match client.complete_chat(&messages, &tool_catalog).await {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!(error = %e, "reply_once: complete_chat 失败");
                    return ReplyOutcome {
                        text: "回复失败（模型调用出错），请重试或检查模型配置。".to_string(),
                        pending_approval: None,
                    };
                }
            };

            if comp.tool_calls.is_empty() {
                final_text = comp.content.clone();
                break;
            }

            // 防重复循环守卫（同 self_drive 算法）。
            let sig: String = comp
                .tool_calls
                .iter()
                .map(|c| format!("{}:{}", c.name, c.arguments))
                .collect::<Vec<_>>()
                .join("|");
            if prev_call_sig.as_deref() == Some(&sig) {
                final_text = if comp.content.trim().is_empty() {
                    "（工具循环已终止，请换一种方式描述需求）".to_string()
                } else {
                    comp.content.clone()
                };
                break;
            }
            prev_call_sig = Some(sig);

            messages.push(LlmChatMessage::assistant_with_tool_calls(
                comp.content.clone(),
                comp.tool_calls.clone(),
            ));

            for call in &comp.tool_calls {
                let risk = assess_action_risk(&call.name, &call.arguments);
                match risk {
                    // High 风险：处置由 plan_high_action 集中判定（安全不变量唯一入口）。
                    // operator_allows_tool() 封装 AGENTX_OPERATOR_DIRECT_EXECUTION +
                    // AGENTX_PERMISSION_PROFILE(operator_full 等) + AGENTX_OPERATOR_ALLOWED_TOOLS。
                    //   - 信任直执（单用户 OS 本机 operator=机主，默认开，见镜像 systemd 单元）
                    //     → Execute：像 Low 一样真实执行并回灌真实结果，不弹批准（默认 OS 行为）。
                    //   - guarded 模式 → 走 T0p2 批准闭环（Pend/Approve→Execute/Reject）：
                    //     🔴 安全不变量：批准才执行、拒绝绝不执行、执行的必须是当初挂起的那一个。
                    ActionRisk::High => {
                        let plan = plan_high_action(
                            operator_allows_tool(&call.name),
                            &decision,
                            &call.name,
                            &call.arguments,
                        );
                        match plan {
                            HighActionPlan::Execute => {
                                // FR-POL-002: human Approve / operator_allows → inject approval_id
                                // so shell.exec PolicyGate allows real execution (not policy_denied).
                                let approved_args = crate::kernel::with_execution_approval(
                                    &call.arguments,
                                    match &decision {
                                        ApprovalDecision::Approve { .. } => {
                                            "human_approve".to_string()
                                        }
                                        _ => format!("operator_allows:{}", call.name),
                                    },
                                );
                                let result = executor
                                    .execute_tool_pub(&call.name, &approved_args)
                                    .await;
                                let result_json = serde_json::to_string(&result.output)
                                    .unwrap_or_else(|_| "{}".to_string());
                                // D-11：高风险工具批准直执也算一次工具执行·记入学习轨迹。
                                reply_tool_results.push(serde_json::json!({
                                    "tool_name": result.tool_name,
                                    "status": result.status,
                                }));
                                messages
                                    .push(LlmChatMessage::tool_result(call.id.clone(), result_json));
                            }
                            HighActionPlan::Pend => {
                                // guarded 首遍：挂起为待批准动作，立即返回让 GUI 渲染批准卡片。
                                // 🔴 绝不执行：只把"待批准"暴露给 GUI，不动系统。
                                let summary = Self::summarize_tool_args(&call.arguments);
                                return ReplyOutcome {
                                    text: if comp.content.trim().is_empty() {
                                        String::new()
                                    } else {
                                        comp.content.clone()
                                    },
                                    pending_approval: Some(PendingApproval {
                                        tool: call.name.clone(),
                                        summary,
                                        args: call.arguments.clone(),
                                    }),
                                };
                            }
                            HighActionPlan::Reject => {
                                // 机主已拒绝该工具：回灌拒绝结果让模型知晓，绝不执行。
                                messages.push(LlmChatMessage::tool_result(
                                    call.id.clone(),
                                    serde_json::json!({
                                        "status": "rejected",
                                        "reason": "operator declined this high-risk action (guarded mode)",
                                    })
                                    .to_string(),
                                ));
                            }
                            HighActionPlan::SkipMismatched => {
                                // 收到批准但与本 call 不匹配（工具名/参数不一致）→ 不执行（防错批）。
                                // 回灌挂起结果，由后续轮次/其它 call 处理；绝不执行未获批的动作。
                                messages.push(LlmChatMessage::tool_result(
                                    call.id.clone(),
                                    serde_json::json!({
                                        "status": "pending_decision",
                                        "reason": "high-risk: requires human approval before execution (guarded mode)",
                                    })
                                    .to_string(),
                                ));
                            }
                        }
                    }
                    ActionRisk::Low => {
                        let result = executor
                            .execute_tool_pub(&call.name, &call.arguments)
                            .await;
                        let result_json = serde_json::to_string(&result.output)
                            .unwrap_or_else(|_| "{}".to_string());
                        eprintln!(
                            "[reply] tool={} status={} err={:?} out_len={}",
                            call.name, result.status, result.error, result_json.len()
                        );
                        // D-11：低风险工具执行记入学习轨迹。
                        reply_tool_results.push(serde_json::json!({
                            "tool_name": result.tool_name,
                            "status": result.status,
                        }));
                        messages.push(LlmChatMessage::tool_result(call.id.clone(), result_json));
                    }
                }
            }
        }
        eprintln!(
            "[reply] 循环结束 final_text_len={} turns_used<= {}",
            final_text.trim().len(),
            MAX_AGENTIC_TURNS
        );

        // 🔴 D-11 学习闭环接通（conversation 路径末尾）：从本轮工具执行构建 ExecutionTrace
        // 并记一次学习结果。best-effort·失败不崩·不影响对话回复。
        {
            let trace = Self::build_trace_from_tool_results(
                &reply_tool_results,
                &format!("conversation_{now_ms}"),
                &agin,
                now_ms,
            );
            self.record_learning_outcome(&trace, "conversation");
        }

        let text = if final_text.trim().is_empty() {
            "（已处理，但模型未给出文本回复，请重试或换一种方式描述需求）".to_string()
        } else {
            final_text
        };
        ReplyOutcome {
            text,
            pending_approval: None,
        }
    }

    /// 高风险工具参数摘要（脱敏 + 截断·供 GUI 批准卡片展示，不展示完整敏感参数）。
    ///
    /// 先经 `redact_sensitive_json` 隐去 secret/token/password/api_key/credential 字段，
    /// 再序列化为单行 JSON 并截断到 200 字符（防爆量参数撑爆卡片）。空对象 → "（无参数）"。
    fn summarize_tool_args(args: &serde_json::Value) -> String {
        let redacted = Self::redact_sensitive_json(args);
        let is_empty = match &redacted {
            serde_json::Value::Object(m) => m.is_empty(),
            serde_json::Value::Null => true,
            _ => false,
        };
        if is_empty {
            return "（无参数）".to_string();
        }
        let s = serde_json::to_string(&redacted).unwrap_or_else(|_| "{}".to_string());
        if s.chars().count() > 200 {
            let truncated: String = s.chars().take(200).collect();
            format!("{truncated}…")
        } else {
            s
        }
    }

    /// JSON 值的简单脱敏（把字符串值截断/隐藏，保留结构供调试）。
    fn redact_sensitive_json(v: &serde_json::Value) -> serde_json::Value {
        match v {
            serde_json::Value::Object(m) => {
                let mut out = serde_json::Map::new();
                for (k, val) in m {
                    let k_low = k.to_ascii_lowercase();
                    if k_low.contains("secret")
                        || k_low.contains("password")
                        || k_low.contains("token")
                        || k_low.contains("api_key")
                        || k_low.contains("credential")
                    {
                        out.insert(k.clone(), serde_json::Value::String("[REDACTED]".into()));
                    } else {
                        out.insert(k.clone(), Self::redact_sensitive_json(val));
                    }
                }
                serde_json::Value::Object(out)
            }
            serde_json::Value::Array(arr) => {
                serde_json::Value::Array(arr.iter().map(Self::redact_sensitive_json).collect())
            }
            other => other.clone(),
        }
    }

    /// 把 fired trigger 变成 REASONING 的 goal：schedule.cron 项用其 prompt，内建/无 prompt 用默认自检 goal。
    fn self_drive_goal_for(&self, fired: &[FiredTrigger]) -> String {
        let executor = SystemAgentXToolExecutor::new("", self.storage_path.clone());
        let mut goals = Vec::new();
        for f in fired {
            if f.action != TriggerAction::StartReasoning {
                continue;
            }
            match executor.schedule_prompt(&f.trigger_id) {
                Some(prompt) => goals.push(prompt),
                None => goals.push(format!(
                    "[{}] 回顾当前状态实体与待办目标,提出推进目标的 StateOp",
                    f.trigger_id
                )),
            }
        }
        if goals.is_empty() {
            "回顾当前状态与目标,提出推进的 StateOp".to_string()
        } else {
            goals.join("; ")
        }
    }

    async fn run_daemon_loop(&self) {
        let shutdown_path = self.storage_path.join("shutdown_signal");
        let config_path = self.storage_path.join("config").join("agent.config.json");
        let identity_path = self.storage_path.join("identity").join("identity.json");
        let heartbeat_dir = self.storage_path.join("heartbeat");
        let _ = std::fs::create_dir_all(&heartbeat_dir);

        let mut agent_config: Option<AgentRuntimeConfig> = None;
        if config_path.exists() {
            if let Ok(data) = std::fs::read_to_string(&config_path) {
                agent_config = serde_json::from_str::<AgentRuntimeConfig>(&data)
                    .ok()
                    .map(AgentRuntimeConfig::with_runtime_env_overrides);
            }
        }
        if agent_config.is_none() {
            agent_config = Some(AgentRuntimeConfig::default().with_runtime_env_overrides());
        }
        if let Some(config) = agent_config.as_ref() {
            config.apply_operator_policy_to_process_env();
        }

        let mut agin = String::new();
        let mut instance_id = String::new();
        if identity_path.exists() {
            if let Ok(data) = std::fs::read_to_string(&identity_path) {
                if let Ok(id) = serde_json::from_str::<serde_json::Value>(&data) {
                    agin = id
                        .get("agin")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    instance_id = id
                        .get("instance_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                }
            }
        }

        // gap-1 fix：AGIN 路径的心跳标识必须用 external_agin（Root 签发，形如
        // `agentnet:agnt-XXXX`），而不是 identity.json 里 LifecycleSupervisor.install
        // 生成的 local install agin（形如 `agin-783fe4ab-...`，install_token 时代残留）。
        // no-master-key（kent 2026-06-01·身份免费）：唯一源 = 明文 external_agin sidecar；
        // vault 回退已删除（写侧已迁明文，两套并存违单源原则）。
        if let Some(ext) = crate::registration::read_external_agin_plaintext(&self.storage_path) {
            agin = ext;
        }

        let poll_interval = agent_config
            .as_ref()
            .map(|c| c.task_poll_interval_ms)
            .unwrap_or(5000);
        let runtime_mode = agent_config
            .as_ref()
            .map(|c| c.runtime_mode)
            .unwrap_or(RuntimeMode::Standalone);

        let mut cmd_mgr = CommandManager::new(self.command_storage_path());
        let _ = cmd_mgr.load_state();
        if cmd_mgr.profile().is_none() && !agin.is_empty() {
            cmd_mgr.init_profile(&agin);
        }
        // EOS 数据面退役：daemon 不再建/持 EOS runtime 客户端做 heartbeat/poll/receipts
        // （端点 /api/v1/runtime/agents 已 502）。agent 身份走树根 HMAC（registration 已收口），
        // 任务源 = 自驱触发 + IM 感知通道。PlatformClient 仍由 delivery/coordinator/tool_executor 用。
        let mut cap_bootstrap = CapabilityBootstrap::new(self.storage_path.join("capability"));
        // T2-1 PG 接线 + T2-2 真嵌入（有 LLM Embedding profile）。
        // PG/embedding 不可用时静默降级到纯内存 + LocalDeterministicEmbedding。
        // T3-1：隔离键用权威 principal_id（agent:<uuid>），不用 AGIN 串。
        let principal_id_daemon = Self::resolve_principal_id(&self.storage_path, &agin);
        let mut mem_mgr = Self::init_memory_manager_with_pg(
            &self.storage_path,
            &principal_id_daemon,
            &self.storage_path,
        )
        .await;
        let mut sync_mgr = StateSyncManager::new(self.storage_path.join("sync"));
        let _ = sync_mgr.load_state();

        match cap_bootstrap.load_all() {
            Ok(()) => {
                let _ = cap_bootstrap.register_agentx_llm_configure_capability();
                let _ = cap_bootstrap.register_agentx_llm_complete_capability();
                let _ = cap_bootstrap.register_host_governance_capabilities();
                // H 软件生态 / 网络能力（flatpak / 应用启动器 / 热点 / 远端挂载·agent 自知）。
                let _ = cap_bootstrap.register_software_ecosystem_capabilities();
                // F（多用户认证）+ G（外设：摄像头 / 打印 / 扫描）能力声明（范式下能力可用·专用面待补）。
                let _ = cap_bootstrap.register_device_and_user_capabilities();
                let cap_evidence = serde_json::json!({
                    "agin": &agin,
                    "status": "capability_bootstrap_ok",
                    "capabilities_loaded": cap_bootstrap.list_capabilities().len(),
                    "skills_loaded": cap_bootstrap.list_skills().len(),
                    "tools_registered": cap_bootstrap.list_tools().len(),
                    "memory_snapshots": cap_bootstrap.list_snapshots().len(),
                    "bootstrapped_at": Utc::now().to_rfc3339(),
                });
                let ev_path = self
                    .storage_path
                    .join("evidence")
                    .join("capability_bootstrap.json");
                let _ = std::fs::create_dir_all(ev_path.parent().unwrap());
                let _ = std::fs::write(
                    &ev_path,
                    serde_json::to_string_pretty(&cap_evidence).unwrap_or_default(),
                );
            }
            Err(e) => {
                let ev_path = self
                    .storage_path
                    .join("evidence")
                    .join("capability_bootstrap_failed.json");
                let _ = std::fs::create_dir_all(ev_path.parent().unwrap());
                let _ = std::fs::write(&ev_path, format!("{{\"error\": \"{}\"}}", e));
            }
        }

        // 任务 ①+②：开机自知办公能力 + 拉起办公套件。
        // ① agent 能力自知：把全套办公能力注册进 agent 能力目录（CapabilityBootstrap），
        //    agent 开机即可枚举"我有审批/HR/日历/文档/项目/表单/BI/邮件/开票/记账/合同/Forge 能力"。
        {
            let mut bootstrap = crate::capability::CapabilityBootstrap::new(
                self.storage_path.join("capability"),
            );
            match crate::office_bridge::register_office_capabilities_into_agent(&mut bootstrap) {
                Ok(n) => tracing::info!(
                    "[office] agent 自知：{n} 条办公能力已注册进能力目录（调用面={}）",
                    crate::office_bridge::office_suite_api_endpoint()
                ),
                Err(e) => tracing::warn!("[office] 办公能力注册失败（agent 自知不完整）: {e}"),
            }
        }
        // ② 拉起办公套件 API（子进程·连内置 PG·探活 /health 标就绪）。dev/无二进制环境如实告警不崩。
        //    句柄存活随 daemon 生命周期（leak 进 daemon 直到进程退出·Drop 终止子进程）。
        let _office_mount = match crate::office_mount::OfficeSuiteMount::spawn_and_wait_ready(30).await
        {
            Ok(mount) => {
                let _ = mount.write_ready_receipt(&self.storage_path);
                tracing::info!("[office] 办公套件就绪：{}", mount.base_url());
                Some(mount)
            }
            Err(e) => {
                tracing::warn!("[office] 办公套件未挂载（agent 仍自知能力·调用面暂不可达）: {e}");
                None
            }
        };

        // path B（kent 2026-05-31）：agent 端 IM 会话回复能力。platform_connected/hybrid 且
        // 已配 LLM + 有 runtime_credential/principal_id 时，在独立线程跑 IM WS 长连接客户端
        // （主 loop 是同步 5s poll，WS 长连接需独立 async runtime，互不干扰）。
        // 缺凭据 / 未配 LLM / 未升级到 WP4 card → NotProvisioned，跳过、不阻断 daemon。
        if matches!(
            runtime_mode,
            RuntimeMode::PlatformConnected | RuntimeMode::Hybrid
        ) {
            self.spawn_im_conversation_client(agent_config.as_ref());
            // rendezvous 感知通道（契约 v1.0）：多会话长连 → 把 IM 消息当自驱触发源
            // （@我才进 REASONING·防失控）。与上面逐会话反应式 im_conversation 正交并存。
            self.spawn_im_channel_client(agent_config.as_ref());
            // 自动 enroll agent（2026-08-06：身份已有→尝试 enroll+claim+conversation）
            self.try_auto_enroll_agent(&instance_id).await;
        }

        let mut heartbeat_counter: u64 = 0;
        let heartbeat_interval: u64 = 60;
        let mut probe_counter: u64 = 0;
        let probe_interval: u64 = 24; // 仿 heartbeat counter(tick 数);poll 5s → ~120s 探活一轮
        let mut sync_counter: u64 = 0;
        let sync_interval: u64 = 300;
        let mut snapshot_counter: u64 = 0;
        let snapshot_interval: u64 = 600;
        // 系统维生闭环：与 poll 对齐节流（默认 5s tick → 每 12 拍 ≈ 60s 尝试一次）
        let mut housekeep_counter: u64 = 0;
        let housekeep_interval_ticks: u64 = 12;
        // 全局资源调度（P0–P3）：10s 节拍（2 tick × 5s），与身份自愈同频
        let mut resource_counter: u64 = 0;
        let resource_interval_ticks: u64 = 2;
        let mut task_counter: u64 = 0;
        let mut error_count: u64 = 0;
        let max_consecutive_errors: u64 = 10;
        // T4-3：降级自愈状态（连续错误达阈值→进降级，而非自杀）。
        // V3.2 持续运行 + V5.0 自我保护：降级≠停止；暂停 command 执行但保留 heartbeat + self-drive。
        let mut degraded_mode: bool = false;
        let degraded_poll_interval_ms: u64 = 60_000; // 降级态拉长 tick 到 60s，防 busy-loop。

        // 2026-08-05 修复：身份重试触发文件去重——只处理比上次新的触发。
        // 初始化为启动时间（UNIX_EPOCH millis 字符串），避免启动后立刻误处理旧的触发文件。
        let mut last_processed_trigger: String = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis().to_string())
            .unwrap_or_default();

        // 2026-08-06：周期身份自检——触发文件只在用户点登录/绑定后写；首启未完成或
        // 无人点击时 daemon 可能长期 unsigned_local（chat_ready 永假 → IM 永不回复）。
        // 每 10s（2 tick × 5s）固定重试（kent 2026-08-07 定：不要退避，固定 10s）：
        // 本地查 card sidecar + HMAC 凭据，缺才走网络重试；全好零开销短路。
        let mut identity_check_counter: u64 = 0;
        let identity_check_interval_ticks: u64 = 2;
        // LLM 配置热加载基线（同 10s 节奏）：OAuth 登录/换配置由 agentx-api 落盘，
        // daemon 是独立进程不共享其内存 shell，需自查文件戳 → reload + respawn IM。
        let mut last_llm_config_stamp: u64 = llm_config_disk_stamp(&self.storage_path);

        let startup_evidence = serde_json::json!({
            "agin": &agin,
            "instance_id": &instance_id,
            "pid": std::process::id(),
            "started_at": Utc::now().to_rfc3339(),
            "modules": ["command", "capability", "skill", "memory", "state_sync"],
            "protocol": {
                "identity": "agin",
                "runtime_profile": "agentx.runtime_profile.v1",
                "llm_role": "planning_only",
                "execution": "deterministic_agentx_kernel"
            },
        });
        let evidence_path = self
            .storage_path
            .join("evidence")
            .join("runtime_startup.json");
        let _ = std::fs::create_dir_all(evidence_path.parent().unwrap());
        let _ = std::fs::write(
            &evidence_path,
            serde_json::to_string_pretty(&startup_evidence).unwrap_or_default(),
        );

        // 主动循环引擎（编译写死、永远在、无 gate）。loop_started 供 uptime。
        let mut self_drive_engine = SelfDriveEngine::new();
        let loop_started = std::time::Instant::now();

        let mut tick = tokio::time::interval(Duration::from_millis(poll_interval));

        // B3/B4 胜任链路：daemon 启动登记 builtin 工具能力进注册表（让注册表 live·职能 agent 可检索）。
        let cap_count = self.load_capability_registry();
        if cap_count > 0 {
            let ev = serde_json::json!({
                "agin": &agin,
                "capabilities": cap_count,
                "source": "builtin",
                "loaded_at": Utc::now().to_rfc3339(),
            });
            let ev_path = self
                .storage_path
                .join("evidence")
                .join("capability_registry.json");
            let _ = std::fs::write(&ev_path, serde_json::to_string_pretty(&ev).unwrap_or_default());
        }

        // B3 适配器矩阵：加载 operator 声明的外部工具（API/CLI·缺省=无声明=无行为变化）。
        let ext_tools = self.load_external_tools();
        if ext_tools > 0 {
            let ev = serde_json::json!({
                "agin": &agin,
                "external_tools": ext_tools,
                "loaded_at": Utc::now().to_rfc3339(),
            });
            let ev_path = self
                .storage_path
                .join("evidence")
                .join("external_tools.json");
            let _ = std::fs::write(&ev_path, serde_json::to_string_pretty(&ev).unwrap_or_default());
        }

        // B5 复合 Skill 引擎：daemon 启动从盘加载已提取技能（跨重启累积·缺省=空库=无行为变化）。
        // D-6：pg 优先 read-through 加载技能·pg 不可用回退 json（旧行为）。
        let skill_loaded = self.load_skill_store_with_pg().await;
        if skill_loaded > 0 {
            let ev = serde_json::json!({
                "agin": &agin,
                "skills_loaded": skill_loaded,
                "loaded_at": Utc::now().to_rfc3339(),
            });
            let ev_path = self
                .storage_path
                .join("evidence")
                .join("skill_store.json");
            let _ = std::fs::write(&ev_path, serde_json::to_string_pretty(&ev).unwrap_or_default());
        }

        // B1 协调底座：daemon 启动时按配置建职能 agent 团队（缺省=空名册=单 agent 旧行为不变）。
        let roster_spawned = self.load_functional_roster();
        if roster_spawned > 0 {
            let snapshot = self.functional_roster_snapshot();
            let ev = serde_json::json!({
                "agin": &agin,
                "spawned": roster_spawned,
                "roster": snapshot.iter().map(|(id, func, phase)| {
                    serde_json::json!({"id": id, "function": func, "phase": phase})
                }).collect::<Vec<_>>(),
                "loaded_at": Utc::now().to_rfc3339(),
            });
            let ev_path = self
                .storage_path
                .join("evidence")
                .join("functional_roster.json");
            let _ = std::fs::write(&ev_path, serde_json::to_string_pretty(&ev).unwrap_or_default());
        }

        loop {
            tick.tick().await;

            // WP-F2：每拍真驱动职能 agent 跑各自 LLM reasoning（按角色注入能力）；
            // 名册空 / 全空 inbox = no-op（不空转烧配额）。
            let roster_now_ms = Utc::now().timestamp_millis().max(0) as u64;
            let _ = self.tick_functional_roster_reasoning(roster_now_ms).await;

            // A-4：Forge 主动调度器每拍 tick——拉本机 inbox → 按职能路由 → 派给本机/跨机
            // 职能 agent → 回写 Discuss 评论。forge-api 不可达时返回空报告·不阻塞主循环。
            // scheduler=None（forge-api 未配置）时整段跳过。
            if let Some(sched) = &self.forge_scheduler {
                let report = sched.tick().await;
                self.write_forge_scheduler_tick_evidence(&agin, sched.daemon_actor(), &report);
            }

            if shutdown_path.exists() {
                let _ = std::fs::remove_file(&shutdown_path);
                let _ = mem_mgr.save_state();
                let _ = sync_mgr.save_state();
                let _ = cmd_mgr.save_state();
                let shutdown_evidence = serde_json::json!({
                    "agin": &agin,
                    "pid": std::process::id(),
                    "shutdown_at": Utc::now().to_rfc3339(),
                    "tasks_processed": task_counter,
                    "errors": error_count,
                });
                let ev_path = self
                    .storage_path
                    .join("evidence")
                    .join("runtime_shutdown.json");
                let _ = std::fs::write(
                    &ev_path,
                    serde_json::to_string_pretty(&shutdown_evidence).unwrap_or_default(),
                );
                let _ = self.remove_pidfile();
                std::process::exit(0);
            }

            probe_counter += 1;
            if probe_counter >= probe_interval {
                probe_counter = 0;
                let clients: Vec<std::sync::Arc<ResilientLlmClient>> = {
                    self.llm_clients.lock().unwrap().values().cloned().collect()
                };
                for c in &clients {
                    c.probe_all().await; // 缓存空则 clients 空,无操作
                }
            }

            heartbeat_counter += 1;
            if heartbeat_counter >= heartbeat_interval {
                heartbeat_counter = 0;
                let hb = self.heartbeat_with_task_count(&agin, &instance_id, task_counter as u32);
                let hb_path = heartbeat_dir.join(format!("hb-{}.json", Utc::now().timestamp()));
                let _ = std::fs::write(
                    &hb_path,
                    serde_json::to_string_pretty(&hb).unwrap_or_default(),
                );
                self.record_runtime_state(&mut sync_mgr, &hb, runtime_mode);
                // EOS 数据面已退役（kent 拍：砍独立 runtime 注册表/心跳）。
                // 心跳只落本地状态文件（上方 hb_path + record_runtime_state），不再 POST
                // EOS /api/v1/runtime/agents/{agin}/heartbeats（已 502 死端点）。
                // agent 身份走树根 HMAC（registration 已收口）；任务源 = 自驱 + IM 感知通道。

                // 2026-08-05 事故修复：read_dir(".").unwrap() 在 heartbeat_dir 权限异常时
                // panic 导致整个 daemon 崩溃 → IM WSS 断连 → 用户消息石沉大海。
                // 旧心跳清理是非关键功能（仅防 hb-*.json 堆积），读不到就跳过，绝不 panic。
                let old_hbs: Vec<_> = match std::fs::read_dir(&heartbeat_dir) {
                    Ok(rd) => rd
                        .filter_map(|e| e.ok())
                        .filter(|e| {
                            e.path()
                                .extension()
                                .map(|ext| ext == "json")
                                .unwrap_or(false)
                                && e.path()
                                    .file_name()
                                    .map(|n| n.to_string_lossy().starts_with("hb-"))
                                    .unwrap_or(false)
                        })
                        .collect(),
                    Err(e) => {
                        tracing::warn!(
                            "heartbeat_dir 不可读，跳过旧心跳清理（非致命）: {} err={e}",
                            heartbeat_dir.display()
                        );
                        Vec::new()
                    }
                };
                if old_hbs.len() > 10 {
                    let mut sorted = old_hbs;
                    sorted.sort_by_key(|e| {
                        e.metadata()
                            .map(|m| m.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH))
                            .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
                    });
                    for old in sorted.iter().take(sorted.len() - 5) {
                        let _ = std::fs::remove_file(old.path());
                    }
                }
            }

            // EOS 任务 poll 已退役：不再 poll EOS /api/v1/runtime/agents 拉任务（端点 502）。
            // daemon 任务源 = 自驱触发（run_self_drive_cycle，下方每 tick）+ IM 感知通道
            // （spawn_im_channel_client，@我即自驱触发）。本地 cmd_mgr + pending tasks 保留。

            // T4-3：降级态暂停 command 执行（heartbeat + self-drive 继续）。
            // 正常态才执行命令；降级态只保留心跳+自检循环，避免持续触发失败路径。
            if !degraded_mode {
                match cmd_mgr.poll() {
                    Ok(_poll_result) => {
                        let _ = cmd_mgr.save_state();
                    }
                    Err(error) => {
                        error_count += 1;
                        self.persist_runtime_error("command_poll_failed", &error.to_string());
                    }
                }

                // EOS 数据面退役：命令本地执行保留，但不再向 EOS ack/回执。
                match self.execute_next_command(&mut cmd_mgr, &agin) {
                    Ok(Some(result)) => {
                        task_counter += 1;
                        error_count = 0;
                        let ev_path = self.storage_path.join("evidence").join(format!(
                            "cmd-{}-{}.json",
                            Utc::now().timestamp(),
                            task_counter
                        ));
                        let _ = std::fs::write(
                            &ev_path,
                            serde_json::to_string_pretty(&result).unwrap_or_default(),
                        );
                        let _ = cmd_mgr.save_state();
                    }
                    Ok(None) => {}
                    Err(error) => {
                        error_count += 1;
                        self.persist_runtime_error("command_execute_failed", &error.to_string());
                    }
                }

                let task_dir = self.storage_path.join("tasks").join("pending");
                if task_dir.exists() {
                    if let Ok(entries) = std::fs::read_dir(&task_dir) {
                        for entry in entries.flatten() {
                            let task_path = entry.path();
                            if task_path.extension().map(|e| e == "json").unwrap_or(false) {
                                match self.process_task(&task_path).await {
                                    Ok(_) => {
                                        task_counter += 1;
                                        error_count = 0;
                                    }
                                    Err(_) => {
                                        error_count += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // ===== 主动循环本体：每 tick 跑 self-drive cycle（REASONING↔WAITING，永远跑、无 gate）=====
            // 现有 heartbeat/platform poll/command/pending 是 agent 持续感知+反应世界的半边;
            // 这里是主动半边:周期自检 + schedule 触发 → 进入 REASONING。命中才写 receipt。
            {
                let now_ms = Utc::now().timestamp_millis().max(0) as u64;
                let uptime_seconds = loop_started.elapsed().as_secs();
                if let Some(receipt) = self.run_self_drive_cycle(
                    &mut self_drive_engine,
                    agent_config.as_ref(),
                    &agin,
                    now_ms,
                    uptime_seconds,
                    task_counter,
                    error_count,
                ).await {
                    let ev_path = self.storage_path.join("evidence").join(format!(
                        "self-drive-{}.json",
                        Utc::now().timestamp()
                    ));
                    let _ = std::fs::create_dir_all(ev_path.parent().unwrap());
                    let _ = std::fs::write(
                        &ev_path,
                        serde_json::to_string_pretty(&receipt).unwrap_or_default(),
                    );
                }
            }

            // ===== 身份重试：周期自检 + 触发文件（2026-08-05/06 修复：启动竞态自愈）=====
            // 根因：agentX 启动时若网络未就绪，身份认证一次性失败降级 unsigned_local，
            // 永不重试 → chat_ready 永远 false → IM 不回复。
            // 双保险：① 周期自检——每 10s 本地查 card sidecar，未领证即重试（不等任何人点按钮）；
            // ② 触发文件——用户点 IM Talk 登录/绑定后 agentx-api / desktop_scheme3 写
            // /opt/agentx/trigger/retry_identity，tick 检查发现新时间戳立即重试。
            // （kent 2026-08-07 定：固定 10s，不要退避）
            identity_check_counter += 1;
            let mut periodic_reason: Option<String> = None;
            if identity_check_counter >= identity_check_interval_ticks {
                identity_check_counter = 0;
                // LLM 配置热加载（身份无关）：文件戳变化 → 清缓存 + respawn IM 客户端
                //（respawn 内部重读 llm sidecar + materialize OAuth token）。
                let stamp = llm_config_disk_stamp(&self.storage_path);
                if stamp != last_llm_config_stamp {
                    last_llm_config_stamp = stamp;
                    tracing::info!(
                        "llm config changed on disk → reload_llm + respawn IM clients (hot-reload)"
                    );
                    self.reload_llm();
                    self.spawn_im_conversation_client(agent_config.as_ref());
                    self.spawn_im_channel_client(agent_config.as_ref());
                }
                // 身份/HMAC 凭据自检：未领证 OR 已领证但 register 失败缺 runtime_credential
                //（后者身份检查不误报，但 IM 网关 HMAC 永不可用 → 独立缺口，2026-08-06）。
                let unsigned = crate::agent_id::load_agent_id_card_plaintext(&self.storage_path)
                    .map(|c| !c.is_signed())
                    .unwrap_or(true);
                // 2026-08-07 修复：cred_missing 必须与所有消费方同路径
                //（credentials/runtime_credential.json，经 read_runtime_credential_plaintext）。
                // 旧查 registration/ 子路径——消费方（im_conversation/im_channel/投影）全读
                // credentials/，路径分裂 → cred_missing 永真 → 10s 死循环（宇机 306 次空转）。
                let cred_missing = crate::registration::read_runtime_credential_plaintext(
                    &self.storage_path,
                )
                .is_none();
                if unsigned {
                    periodic_reason = Some("periodic_unsigned_check".to_string());
                } else if cred_missing {
                    periodic_reason = Some("periodic_credential_missing".to_string());
                }
            }
            let periodic_identity_retry = periodic_reason.is_some();
            let trigger_json = std::fs::read_to_string("/opt/agentx/trigger/retry_identity")
                .ok()
                .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok());
            let trigger_new = trigger_json
                .as_ref()
                .and_then(|t| t.get("triggered_at").and_then(|v| v.as_str()))
                .map(|ta| !ta.is_empty() && ta > last_processed_trigger.as_str())
                .unwrap_or(false);
            if periodic_identity_retry || trigger_new {
                {
                    let (triggered_at, reason): (String, String) = if trigger_new {
                        let t = trigger_json.as_ref().expect("trigger_new implies trigger_json");
                        let ta = t
                            .get("triggered_at")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let r = t
                            .get("reason")
                            .and_then(|v| v.as_str())
                            .unwrap_or("unknown")
                            .to_string();
                        last_processed_trigger = ta.clone();
                        (ta, r)
                    } else {
                        (
                            std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_millis().to_string())
                                .unwrap_or_default(),
                            periodic_reason
                                .clone()
                                .unwrap_or_else(|| "periodic_check".to_string()),
                        )
                    };
                    tracing::info!(
                        "identity retry start (reason={reason}, triggered_at={triggered_at}) — \
                         will bootstrap_agent_id + register + reload LLM + reconnect WSS"
                    );

                        // 执行身份认证重试（bootstrap_agent_id + register_with_agin）
                        let root_url = std::env::var("ROOT_IDENTITY_URL")
                            .unwrap_or_else(|_| "https://api.agentnet.ink/identity".to_string());
                        let outcome = crate::agent_id::bootstrap_agent_id(
                            &self.storage_path,
                            &root_url,
                        )
                        .await;
                        let retry_ok = match &outcome {
                            crate::agent_id::SelfRegisterOutcome::Signed(card) => {
                                // 注册到 AGIN（同启动时逻辑）
                                let reg_flow = crate::registration::RegistrationFlow::new(
                                    self.storage_path.join("registration"),
                                );
                                let local_id = crate::agent_id::AgentIdentity::from_outcome(&outcome).local_id;
                                match reg_flow
                                    .register_with_agin_async(
                                        &root_url,
                                        &card.agin,
                                        "agentx-daemon",
                                        env!("CARGO_PKG_VERSION"),
                                        &local_id,
                                        card.to_kernel_card(),
                                    )
                                    .await
                                {
                                    Ok((_, Some(cred))) => {
                                        // 2026-08-07 修复：走 persist_runtime_credential_plaintext
                                        //（credentials/ 统一路径 + create_dir_all + 0600），写后回读校验
                                        // fail-closed。旧写 registration/ 子路径且无建目录——fs::write
                                        // 静默失败（let _ 吞错）→ credential 永没落盘 → IM 死循环。
                                        let secret_payload = serde_json::json!({
                                            "credential_ref": &cred.credential_ref,
                                            "api_key": &cred.api_key,
                                            "api_secret": &cred.api_secret,
                                            "agent_id": &cred.agent_id,
                                            "organization_id": &cred.organization_id,
                                            "stored_at": chrono::Utc::now().to_rfc3339(),
                                        });
                                        crate::registration::persist_runtime_credential_plaintext(
                                            &self.storage_path,
                                            &secret_payload.to_string(),
                                        );
                                        // 回读校验：没落盘/缺 api_secret 就不算成功，下轮继续 retry。
                                        let verified = crate::registration::read_runtime_credential_plaintext(
                                            &self.storage_path,
                                        )
                                        .and_then(|raw| {
                                            serde_json::from_str::<serde_json::Value>(&raw).ok()
                                        })
                                        .and_then(|v| {
                                            v.get("api_secret")
                                                .and_then(|s| s.as_str())
                                                .map(|s| !s.is_empty())
                                        })
                                        .unwrap_or(false);
                                        if verified {
                                            tracing::info!(
                                                "identity retry SUCCESS — signed + registered + credential stored (read-back verified)"
                                            );
                                            true
                                        } else {
                                            tracing::warn!(
                                                "identity retry: credential persist verification FAILED (sidecar unreadable after write) — will retry next cycle"
                                            );
                                            false
                                        }
                                    }
                                    Ok((_, None)) => {
                                        // 2026-08-07：注册响应无 runtime_credential ≠ 成功——
                                        // credential 没到手不算成，下轮 cred_missing 继续触发 retry。
                                        // 旧记 success 会写假 evidence 掩盖死循环。
                                        tracing::warn!(
                                            "identity retry: signed + registered but response has NO runtime_credential — will retry next cycle"
                                        );
                                        false
                                    }
                                    Err(e) => {
                                        tracing::warn!(
                                            error = %e,
                                            "identity retry: register_with_agin failed (non-fatal)"
                                        );
                                        false
                                    }
                                }
                            }
                            crate::agent_id::SelfRegisterOutcome::UnsignedLocal { reason, .. } => {
                                tracing::warn!(
                                    reason = %reason,
                                    "identity retry failed — still unsigned_local (network still unreachable?)"
                                );
                                false
                            }
                        };

                        if retry_ok {
                            // 热加载 LLM + 重连 WSS：spawn_im_conversation_client / spawn_im_channel_client
                            // 内部会重新读 llm_config sidecar + materialize OAuth token（热加载），
                            // 并起新的 WSS 连接（旧连接因 IM 侧单连接约束自然断开）。
                            tracing::info!(
                                "identity retry OK → reloading LLM + reconnecting IM WSS (spawn_im_*_client)"
                            );
                            self.spawn_im_conversation_client(agent_config.as_ref());
                            self.spawn_im_channel_client(agent_config.as_ref());
                            // 自动 enroll agent（2026-08-06：身份刚建立→立即 enroll+claim+conversation）
                            self.try_auto_enroll_agent(&instance_id).await;
                            // 重投影 agent-status.json（让 chat_ready 立即反映新状态）
                            let _ = crate::im_agent_status_projection::write_projection(
                                &self.storage_path,
                            );
                            // 记 evidence
                            let ev = serde_json::json!({
                                "agin": &agin,
                                "triggered_at": triggered_at,
                                "reason": reason,
                                "retry_result": "success",
                                "reloaded": ["llm_config", "im_wss"],
                                "ts": chrono::Utc::now().to_rfc3339(),
                            });
                            let ev_path = self
                                .storage_path
                                .join("evidence")
                                .join(format!("identity_retry-{}.json", chrono::Utc::now().timestamp()));
                            let _ = std::fs::create_dir_all(ev_path.parent().unwrap());
                            let _ = std::fs::write(
                                &ev_path,
                                serde_json::to_string_pretty(&ev).unwrap_or_default(),
                            );
                        }
                }
            }

            // 周期 auto-enroll（2026-08-06）：身份已好但用户后登录 IM Talk 的场景。
            // 与 identity_check 同频（10s），try_auto_enroll_agent 内部有幂等保护。
            // （kent 2026-08-07 定：固定 10s，不要退避）
            if identity_check_counter == 0 {
                self.try_auto_enroll_agent(&instance_id).await;
            }

            // ===== OS 系统维生闭环（CPU/内存/磁盘 · 监测→阈值→策略清理→回执）=====
            // 产品定调：正常 OS 应有能力，随 daemon 常驻，不依赖用户先装监控套件。
            housekeep_counter += 1;
            if housekeep_counter >= housekeep_interval_ticks {
                housekeep_counter = 0;
                // 周期重投影 agent-status.json（Talk UI 探针自愈：启动竞态/外部改写
                // 导致的 running=false 陈迹，下一拍纠正；housekeep 节流同频，零额外成本）。
                let _ = crate::im_agent_status_projection::write_projection(&self.storage_path);
                if let Some(hk) =
                    crate::host_housekeep::maybe_run_throttled(&self.storage_path, &agin)
                {
                    tracing::info!(
                        target: "host_housekeep",
                        receipt_id = %hk.receipt_id,
                        overall = ?hk.overall,
                        "agentX tick housekeep complete"
                    );
                }
            }

            // ===== 全局资源调度（CPU/内存/GPU · DEVPLAN 2026-08-07）=====
            // kill-switch: AGENTX_RESOURCE_MANAGER=off 时零 I/O；默认 on 写 P0 遥测。
            resource_counter += 1;
            if resource_counter >= resource_interval_ticks {
                resource_counter = 0;
                if let Some(rr) = crate::resource::maybe_run_throttled(&self.storage_path) {
                    tracing::info!(
                        target: "resource_manager",
                        decisions = rr.decisions,
                        telemetry = rr.telemetry_written,
                        trigger = %rr.trigger,
                        "agentX resource tick"
                    );
                }
            }

            sync_counter += 1;
            if sync_counter >= sync_interval {
                sync_counter = 0;
                if let Ok(record) = sync_mgr.sync_bidirectional("platform") {
                    let ev_path = self
                        .storage_path
                        .join("evidence")
                        .join(format!("sync-{}.json", record.sync_id));
                    let _ = std::fs::create_dir_all(ev_path.parent().unwrap());
                    let _ = std::fs::write(
                        &ev_path,
                        serde_json::to_string_pretty(&record).unwrap_or_default(),
                    );
                }
                let _ = sync_mgr.save_state();
            }

            snapshot_counter += 1;
            if snapshot_counter >= snapshot_interval {
                snapshot_counter = 0;
                if let Ok(snapshot_id) = mem_mgr.create_snapshot("auto") {
                    let ev_path = self
                        .storage_path
                        .join("evidence")
                        .join(format!("snapshot-{}.json", snapshot_id));
                    let _ = std::fs::create_dir_all(ev_path.parent().unwrap());
                    let _ = std::fs::write(&ev_path, serde_json::json!({"snapshot_id": snapshot_id, "created_at": Utc::now().to_rfc3339()}).to_string());
                }
                let _ = mem_mgr.save_state();
            }

            // T4-3：连续错误达阈值→进降级自愈（V3.2 持续运行 + V5.0 自我保护：降级而非自杀）。
            // 降级态：暂停 command 执行、拉长 tick 间隔、保留 heartbeat + self-drive、记警告 evidence。
            // 成功时（error_count=0）恢复正常态。不调用 process::exit(1)。
            if error_count >= max_consecutive_errors && !degraded_mode {
                let _ = mem_mgr.save_state();
                let _ = sync_mgr.save_state();
                let _ = cmd_mgr.save_state();
                degraded_mode = true;
                let degraded_evidence = serde_json::json!({
                    "agin": &agin,
                    "pid": std::process::id(),
                    "consecutive_errors": error_count,
                    "max_errors": max_consecutive_errors,
                    "action": "entering_degraded_mode",
                    "note": "暂停 command 执行；保留 heartbeat + self-drive；等待错误条件恢复后自愈",
                    "degraded_poll_interval_ms": degraded_poll_interval_ms,
                    "timestamp": Utc::now().to_rfc3339(),
                });
                let ev_path = self
                    .storage_path
                    .join("evidence")
                    .join("runtime_degraded_mode.json");
                let _ = std::fs::create_dir_all(ev_path.parent().unwrap());
                let _ = std::fs::write(
                    &ev_path,
                    serde_json::to_string_pretty(&degraded_evidence).unwrap_or_default(),
                );
                tracing::warn!(
                    consecutive_errors = error_count,
                    "T4-3: entering degraded mode (command execution paused, heartbeat+self-drive continue)"
                );
                // 降级态下补一次长 sleep，拉长实际 tick 间隔，防止 busy-loop。
                tokio::time::sleep(Duration::from_millis(degraded_poll_interval_ms)).await;
            }
            // 降级自愈：成功后重置错误计数 + 退出降级态。
            if degraded_mode && error_count == 0 {
                degraded_mode = false;
                let recovery_evidence = serde_json::json!({
                    "agin": &agin,
                    "pid": std::process::id(),
                    "action": "recovered_from_degraded_mode",
                    "timestamp": Utc::now().to_rfc3339(),
                });
                let ev_path = self
                    .storage_path
                    .join("evidence")
                    .join("runtime_degraded_recovery.json");
                let _ = std::fs::create_dir_all(ev_path.parent().unwrap());
                let _ = std::fs::write(
                    &ev_path,
                    serde_json::to_string_pretty(&recovery_evidence).unwrap_or_default(),
                );
                tracing::info!("T4-3: recovered from degraded mode, resuming normal operation");
            }

        }
    }

    fn command_storage_path(&self) -> PathBuf {
        self.storage_path.join("command")
    }

    /// path B：在主 tokio runtime 上 spawn IM 会话回复客户端 task（WP-E 阶段2）。
    /// 原来用 std::thread::spawn + 独立 tokio runtime，现统一到主 runtime，消除双 runtime 开销。
    /// no-master-key（kent 2026-06-01）：优先从明文 sidecar 读 runtime_credential，
    /// 缺失才回退 vault（需 AGENTX_MASTER_KEY）。未配 LLM / NotProvisioned → 记 evidence 后跳过，不阻断 daemon。
    fn spawn_im_conversation_client(&self, agent_config: Option<&AgentRuntimeConfig>) {
        // daemon 必须已 provisioned（有 agent.config.json）才起 IM 模块。
        let Some(_config) = agent_config else {
            return;
        };
        // 裁定 c：LLM 配置唯一源 = llm.json sidecar。未配（provider 空/无文件）→ 不启 IM 模块。
        let Some(mut llm_config) =
            LlmConfig::load_from_sidecar(std::path::Path::new(&self.storage_path))
        else {
            return;
        };
        // OAuth 配置只有 token 文件、无明文 api_key 时，回帖路径会报 llm_not_configured。
        // 启动时 materialize（含过期 refresh）把 access_token 填进 api_key。
        if llm_config.api_key.trim().is_empty() {
            if let Ok(m) = crate::llm_profiles::materialize_endpoint_for_request(
                &self.storage_path,
                &llm_config,
            ) {
                llm_config = m;
            }
        }
        // no-master-key：唯一源 = 明文 runtime_credential sidecar；vault 回退已删除。
        // 明文缺失 → IM 模块跳过（非致命，daemon 其他功能不受影响）。
        if crate::registration::read_runtime_credential_plaintext(&self.storage_path).is_none() {
            return;
        }
        // im_base_url：**IM API 面**，禁止用 ROOT_IDENTITY_URL / server_url（identity）。
        // 宇 2026-08-02 事故：回落 identity → agent 收不到 Talk 消息 → 「对话不了」。
        // 优先级：AGENTX_IM_API_BASE → IM_API_URL → AGENTX_IM_BASE_URL → 公网默认。
        let im_base_url = ["AGENTX_IM_API_BASE", "IM_API_URL", "AGENTX_IM_BASE_URL"]
            .iter()
            .find_map(|k| {
                std::env::var(k)
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .map(|u| {
                // Strip accidental /identity suffix if mis-copied from ROOT_IDENTITY_URL.
                let t = u.trim_end_matches('/').to_string();
                t.strip_suffix("/identity")
                    .map(|s| s.to_string())
                    .unwrap_or(t)
            })
            .unwrap_or_else(|| "https://api.agentnet.ink".to_string());
        let im_base_url = im_base_url.trim().to_string();
        if im_base_url.is_empty() {
            return;
        }
        let storage_path = self.storage_path.clone();
        let evidence_path = self
            .storage_path
            .join("evidence")
            .join("im_conversation_client.json");

        // 在主 tokio runtime 上 spawn — 不再 std::thread + 独立 runtime（WP-E 阶段2）。
        tokio::spawn(async move {
            // no-master-key：唯一源 = 明文 runtime_credential sidecar；传 None master_key。
            let mut client = match crate::im_conversation::ImConversationClient::from_plaintext_sidecar(
                &im_base_url,
                llm_config,
                storage_path,
            ) {
                Ok(client) => client,
                Err(error) => {
                    // NotProvisioned 等：记 evidence（不含 secret），跳过。
                    let _ = std::fs::create_dir_all(evidence_path.parent().unwrap());
                    let _ = std::fs::write(
                        &evidence_path,
                        serde_json::json!({
                            "status": "skipped",
                            "reason": error.to_string(),
                            "at": Utc::now().to_rfc3339(),
                        })
                        .to_string(),
                    );
                    return;
                }
            };
            let _ = std::fs::create_dir_all(evidence_path.parent().unwrap());
            let _ = std::fs::write(
                &evidence_path,
                serde_json::json!({
                    "status": "started",
                    "principal_id": client.principal_id(),
                    "im_base_url": &im_base_url,
                    "at": Utc::now().to_rfc3339(),
                })
                .to_string(),
            );
            client.run().await;
        });
    }

    /// rendezvous 感知通道客户端（契约 v1.0·im_channel.rs）：多会话长连 WSS /agent/stream，
    /// 把每条 IM 消息当自驱触发源（@我才进 REASONING·防失控）。有 runtime_credential + 已配 LLM
    /// 才连，缺任一 → 记 evidence(skipped) 后跳过，不阻断 daemon。IM 端点未上（M1-M5 在建）时
    /// 长连会快速失败并固定 10s 重连（kent 2026-08-07 定：不要退避），不影响 daemon 其它功能。
    fn spawn_im_channel_client(&self, agent_config: Option<&AgentRuntimeConfig>) {
        // 必须 provisioned + 已配 LLM + 有明文 runtime_credential（与 im_conversation 同前置）。
        if agent_config.is_none() {
            return;
        }
        let Some(mut llm_config) =
            LlmConfig::load_from_sidecar(std::path::Path::new(&self.storage_path))
        else {
            return;
        };
        if llm_config.api_key.trim().is_empty() {
            if let Ok(m) = crate::llm_profiles::materialize_endpoint_for_request(
                &self.storage_path,
                &llm_config,
            ) {
                llm_config = m;
            }
        }
        if crate::registration::read_runtime_credential_plaintext(&self.storage_path).is_none() {
            return;
        }
        // IM_BASE：与 im_conversation 同源（AGENTX_IM_API_BASE 优先）。
        // 禁止默认 www 营销站；Talk 消息在 api.agentnet.ink IM API。
        let im_base_url = ["AGENTX_IM_API_BASE", "AGENTX_IM_BASE_URL", "IM_API_URL"]
            .iter()
            .find_map(|k| {
                std::env::var(k)
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .map(|u| {
                let t = u.trim_end_matches('/').to_string();
                t.strip_suffix("/identity")
                    .map(|s| s.to_string())
                    .unwrap_or(t)
            })
            .unwrap_or_else(|| "https://api.agentnet.ink".to_string());

        let storage_path = self.storage_path.clone();
        let evidence_path = self
            .storage_path
            .join("evidence")
            .join("im_channel_client.json");

        tokio::spawn(async move {
            let mut client = match crate::im_channel::ImChannelClient::from_plaintext_sidecar(
                &im_base_url,
                llm_config,
                storage_path,
            ) {
                Ok(client) => client,
                Err(error) => {
                    let _ = std::fs::create_dir_all(evidence_path.parent().unwrap());
                    let _ = std::fs::write(
                        &evidence_path,
                        serde_json::json!({
                            "status": "skipped",
                            "reason": error.to_string(),
                            "channel": "rendezvous_agent_stream",
                            "at": Utc::now().to_rfc3339(),
                        })
                        .to_string(),
                    );
                    return;
                }
            };
            let _ = std::fs::create_dir_all(evidence_path.parent().unwrap());
            let _ = std::fs::write(
                &evidence_path,
                serde_json::json!({
                    "status": "started",
                    "channel": "rendezvous_agent_stream",
                    "principal_id": client.principal_id(),
                    "im_base_url": &im_base_url,
                    "perception_gate": "mentioned_or_direct_only",
                    "at": Utc::now().to_rfc3339(),
                })
                .to_string(),
            );
            client.run().await;
        });
    }

    /// 自动 enroll + claim + 建 human-agent 会话（2026-08-06 修复：IM 激活链路缺口）。
    ///
    /// 根因：删除 firstboot HTML 壳后，无人做 agent enrollment。daemon 能自愈身份 + WSS，
    /// 但 IM 后端不知道把哪个人类消息路由给这个 agent → Talk 列表空 → 对话不了。
    ///
    /// 此方法在 daemon 启动 + 周期自愈 + identity retry 成功后调用：
    /// 1. 检查已 enrolled（evidence 文件）→ 跳过
    /// 2. 读 agent identity card → 取 agin + principal_id（缺→跳过，身份还没好）
    /// 3. 读 human session（load_session_with_im_fallback→自动从 IM Talk 凭据派生）
    /// 4. 非 Main session → 跳过（用户还没登录 IM Talk）
    /// 5. enroll_bind_main_agent_http（enroll + claim + conversation，幂等·409 OK）
    /// 6. 成功 → 写 evidence；失败 → warn（非致命，下轮重试）
    async fn try_auto_enroll_agent(&self, instance_id: &str) {
        // ① 已 enrolled → 跳过（幂等保护，避免每 10s 重复调 IM 后端）
        let enrolled_stamp = self
            .storage_path
            .join("evidence")
            .join("im_enrolled.json");
        if enrolled_stamp.exists() {
            return;
        }

        // ② 读 agent identity card → agin + principal_id
        let Some(card) = crate::agent_id::load_agent_id_card_plaintext(&self.storage_path) else {
            return;
        };
        if !card.is_signed() {
            return;
        }
        let Some(principal_id) = card.principal_id.as_ref().filter(|s| !s.is_empty()) else {
            tracing::debug!("auto-enroll: principal_id not yet assigned, skipping");
            return;
        };

        // ③ 读 human session（load_session_with_im_fallback 自动从 IM Talk 凭据派生 Main）
        let session = match crate::human_session::load_session_with_im_fallback(&self.storage_path) {
            Ok(s) => s,
            Err(e) => {
                tracing::debug!(error = %e, "auto-enroll: load session failed, skipping");
                return;
            }
        };
        if session.role != crate::human_session::SessionRole::Main {
            tracing::debug!(
                role = ?session.role,
                "auto-enroll: not Main session (user hasn't logged in to IM Talk), skipping"
            );
            return;
        }
        let Some(access_token) = session
            .operator_session_token
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| session.access_token.clone())
            .filter(|s| !s.is_empty())
        else {
            tracing::debug!("auto-enroll: no access_token in session, skipping");
            return;
        };

        // ④ enroll + claim + conversation（blocking HTTP → spawn_blocking）
        let im_base = crate::human_session::im_api_base();
        let agin = card.agin.clone();
        let principal_id = principal_id.clone();
        let display_name = format!("AgentX-{}", &agin[..agin.len().min(12)]);
        let instance_id = instance_id.to_string();

        let result = tokio::task::spawn_blocking(move || {
            let enroll_req = crate::desktop_scheme3::AgentImEnrollRequest {
                agin: agin.clone(),
                display_name,
                instance_id,
                principal_id: Some(principal_id.clone()),
            };
            crate::desktop_scheme3::enroll_bind_main_agent_http(
                &im_base,
                &access_token,
                &enroll_req,
                &principal_id,
            )
        })
        .await;

        match result {
            Ok(Ok(json)) => {
                tracing::info!(
                    principal_id = %json.get("agent_principal_id").and_then(|v| v.as_str()).unwrap_or(""),
                    "auto-enroll SUCCESS — agent enrolled + claimed + conversation created"
                );
                let _ = std::fs::create_dir_all(enrolled_stamp.parent().unwrap());
                let _ = std::fs::write(
                    &enrolled_stamp,
                    serde_json::json!({
                        "status": "enrolled",
                        "at": Utc::now().to_rfc3339(),
                        "principal_id": json.get("agent_principal_id").and_then(|v| v.as_str()),
                        "conversation_id": json.get("conversation_id").and_then(|v| v.as_str()),
                    })
                    .to_string(),
                );
            }
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "auto-enroll failed (non-fatal, will retry next cycle)");
            }
            Err(e) => {
                tracing::warn!(error = %e, "auto-enroll: spawn_blocking join failed");
            }
        }
    }

    // platform-task → runtime-command 映射：EOS poll 退役后 lib 无调用方（单测仍覆盖契约），
    // 保留供 IM/自驱触发的任务转命令路径复用。
    #[allow(dead_code)]
    fn runtime_command_type_from_platform_task(task_type: &str) -> CommandType {
        match task_type {
            "diagnostic" | "health_check" | "runtime.status" | "runtime.diagnostic" => {
                CommandType::Diagnostic
            }
            "config_update" => CommandType::ConfigUpdate,
            "agentx.llm.configure" | "llm.configure" => CommandType::AgentXLlmConfigure,
            "agentx.llm.complete" | "llm.complete" => CommandType::AgentXLlmComplete,
            "fleet.deployment.install" | "deployment.install" => {
                CommandType::FleetDeploymentInstall
            }
            "fleet.deployment.rollback" | "deployment.rollback" => {
                CommandType::FleetDeploymentRollback
            }
            "host.security.audit" => CommandType::HostSecurityAudit,
            "host.security.manage" => CommandType::HostSecurityManage,
            "host.firewall.audit" => CommandType::HostFirewallAudit,
            "host.ssh.policy.check" => CommandType::HostSshPolicyCheck,
            "host.patch.policy.manage" => CommandType::HostPatchPolicyManage,
            "upgrade" | "upgrade.apply" => CommandType::Upgrade,
            "restart" | "service.restart" => CommandType::Restart,
            "shell" | "shell.exec" => CommandType::Shell,
            "industrial_control" => CommandType::IndustrialControl,
            "physical_control" => CommandType::PhysicalControl,
            _ => CommandType::Custom,
        }
    }

    #[allow(dead_code)]
    fn platform_command_receipt_result(
        command_type: &str,
        decision: ControlledCommandDecision,
        instance_id: &str,
    ) -> serde_json::Value {
        let host_asset_profile = HostAssetProfile::collect(instance_id);
        serde_json::json!({
            "command_type": command_type,
            "queued": decision.direct_execution_allowed(),
            "policy_decision": {
                "decision": decision.as_str(),
                "direct_execution_allowed": decision.direct_execution_allowed(),
                "approval_required": decision.approval_required(),
                "high_risk_requires_approval": host_asset_profile.command_policy.high_risk_requires_approval,
            },
            "host_asset_profile": host_asset_profile,
            "asset_profile_version": host_asset_profile.evidence_version(),
            "evidence_refs": ["host_asset_profile", "policy_decision", "runtime_receipt"],
        })
    }

    #[allow(dead_code)]
    fn runtime_command_from_platform_task(task: PlatformTask, target_agin: &str) -> RuntimeCommand {
        let command_type = Self::runtime_command_type_from_platform_task(&task.task_type);
        let priority = match task.priority {
            TaskPriority::Low => 10,
            TaskPriority::Normal => 50,
            TaskPriority::High => 80,
            TaskPriority::Critical => 100,
        };
        let mut command = RuntimeCommand::new(
            command_type,
            &task.task_type,
            &Self::sanitize_json_for_local_persistence(&task.payload).to_string(),
            target_agin,
        )
        .with_source("platform")
        .with_priority(priority);
        command.command_id = task.task_id.clone();
        if let Some(deadline) = task.deadline {
            let ttl = (deadline - Utc::now()).num_seconds();
            if ttl > 0 {
                command.expires_at = Some(deadline);
            }
        }
        command
            .metadata
            .insert("assigned_at".to_string(), task.assigned_at.to_rfc3339());
        command.metadata.insert(
            "source".to_string(),
            format!("{:?}", task.source).to_lowercase(),
        );
        command
    }

    fn runtime_io_error(kind: std::io::ErrorKind, message: impl Into<String>) -> RuntimeError {
        RuntimeError::Io(std::io::Error::new(kind, message.into()))
    }

    fn skill_receipt_success(status: ExecutionStatus) -> bool {
        matches!(status, ExecutionStatus::Completed)
    }

    fn safe_runtime_receipt_file_name(id: &str) -> String {
        let safe: String = id
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        if safe.is_empty() {
            "runtime-receipt".to_string()
        } else {
            safe
        }
    }

    fn persist_skill_run_receipt(
        &self,
        receipt: &SkillRunReceipt,
    ) -> Result<PathBuf, RuntimeError> {
        let receipt_id = Self::safe_runtime_receipt_file_name(&receipt.receipt_id);
        let rel = std::path::Path::new("evidence")
            .join("skill_runs")
            .join(format!("{receipt_id}.json"));
        let payload = serde_json::to_string_pretty(receipt)?;
        self.state_store
            .write(&rel, payload.as_bytes())
            .map_err(|e| RuntimeError::Io(std::io::Error::other(e.to_string())))?;
        Ok(self.state_store.resolve(&rel))
    }

    async fn execute_skill_kernel_for_task(
        &self,
        task_id: &str,
        task_type: &str,
        payload: &serde_json::Value,
        agin: &str,
    ) -> Result<Option<SkillRunReceipt>, RuntimeError> {
        let effective_agin = if agin.trim().is_empty() {
            "agin-local"
        } else {
            agin
        };
        // T2-1 PG 接线 + T2-2 真嵌入（sync wrapper，内部 block_in_place 安全）。
        // PG/embedding 不可用时静默降级。
        // T3-1：隔离键用权威 principal_id（agent:<uuid>），不用 AGIN 串。
        let principal_id_skill = Self::resolve_principal_id(&self.storage_path, effective_agin);
        let mut memory = Self::init_memory_manager_sync(
            &self.storage_path,
            &principal_id_skill,
            &self.storage_path,
        );
        if memory.profile().is_none() {
            memory.init_profile(effective_agin);
        }

        let sanitized_payload = Self::sanitize_json_for_local_persistence(payload);
        let scenario = format!("{task_type} {sanitized_payload}");
        let recall_results = memory.recall(
            MemoryRecallQuery::new(&scenario)
                .with_limit(8)
                .with_scenarios(vec![task_type]),
        ).await;
        let memory_refs: Vec<String> = recall_results
            .iter()
            .map(|result| result.entry_id.clone())
            .collect();

        let mut capability = CapabilityBootstrap::new(self.storage_path.join("capability"));
        capability.load_all().map_err(|error| {
            Self::runtime_io_error(
                std::io::ErrorKind::InvalidData,
                format!("capability load failed before skill execution: {error}"),
            )
        })?;
        let _ = capability.register_agentx_llm_configure_capability();
        let _ = capability.register_agentx_llm_complete_capability();
        let _ = capability.register_host_governance_capabilities();
        let _ = capability.register_software_ecosystem_capabilities();
        let _ = capability.register_device_and_user_capabilities();
        let available_tools: Vec<String> = capability
            .list_tools()
            .iter()
            .map(|tool| tool.tool_id.clone())
            .collect();
        let skill_matches = capability.match_skills(&scenario, &available_tools, &memory_refs);
        let Some(skill) = skill_matches.first() else {
            return Ok(None);
        };

        let receipt = capability
            .run_skill(SkillRunRequest {
                skill_id: Some(skill.skill_id.clone()),
                task_id: Some(task_id.to_string()),
                agin: effective_agin.to_string(),
                scenario,
                context: serde_json::json!({
                    "task_id": task_id,
                    "task_type": task_type,
                    "payload": sanitized_payload,
                    "memory_refs": memory_refs,
                    "protocol": {
                        "identity": "agin",
                        "llm_role": "planning_only",
                        "execution": "deterministic_agentx_kernel"
                    }
                }),
                memory_refs,
                available_tools,
            })
            .await
            .map_err(|error| {
                Self::runtime_io_error(
                    std::io::ErrorKind::PermissionDenied,
                    format!("skill execution rejected by AgentX kernel: {error}"),
                )
            })?;
        let _ = self.persist_skill_run_receipt(&receipt)?;
        Ok(Some(receipt))
    }

    // [已删] poll_platform_tasks_async / poll_platform_tasks：
    // EOS 任务 poll 数据面（poll_tasks_http/ack_task_http → /api/v1/runtime/agents，已 502 退役）。
    // daemon 任务源现 = 自驱触发（run_self_drive_cycle）+ IM 感知通道（spawn_im_channel_client）。
    // 对话执行单元 execute_agentx_conversation_task 保留（IM/自驱路径与单测复用）。
    #[allow(dead_code)]
    async fn execute_agentx_conversation_task(
        &self,
        task: &PlatformTask,
        agin: &str,
        // 裁定 c：LLM 配置改从 llm.json sidecar 读，agent_config 不再作 LLM 源（保留接口）。
        _agent_config: Option<&AgentRuntimeConfig>,
    ) -> Result<serde_json::Value, RuntimeError> {
        use crate::conversation::{AgentXConversationToolCall, AgentXConversationToolExecutor};
        use agentx_soul::capability::ToolCall as NativeToolCall;

        // T2-3：platform task 路径改用 native function-calling agentic loop（对齐
        // im_conversation.rs generate_reply_detached WP-C 回路）。
        // 旧实现：complete_chat(tools=&[]) → AgentXConversationModelOutput::parse(prompt-JSON)。
        // 新实现：tool_catalog 传 tools → 解析 native tool_calls → spawn_blocking execute →
        //         回灌 tool_result 消息 → MAX_AGENTIC_TURNS → 审批门 → 构建 receipt。
        // SSRF 硬防(redirect::none + resolve_to_addrs) 在 conversation.rs 侧维持不变。

        // 🔴 2026-08-05 调整：MAX_AGENTIC_TURNS → 200（对齐 Claude Code 100 / Trae 200 量级）。
        // 旧值 8 卡死正常多步任务；200 足够覆盖复杂对话·死循环检测 + wrap-up 保底兜底失控。
        const MAX_AGENTIC_TURNS: usize = 200;

        let organization_id = std::env::var("AX_ORG_ID").unwrap_or_default();
        let input = AgentXConversationInput::from_platform_payload(
            &task.task_id,
            agin,
            &organization_id,
            &task.payload,
        );
        // 裁定 c：LLM 配置唯一源 = llm_routing.json / llm.json sidecar（不再读 agent_config.llm）。
        // 路由优先按 Conversation 场景选 profile；降级回旧 LlmEndpoint。
        let client = self.resilient_for(Scenario::Conversation).map_err(|error| {
            RuntimeError::Io(std::io::Error::new(std::io::ErrorKind::Other, error))
        })?;
        let executor = SystemAgentXToolExecutor::new(agin, self.storage_path.clone());
        let tool_catalog = ConversationAutonomyEngine::tool_catalog(&input);

        let mut messages: Vec<LlmChatMessage> = vec![
            LlmChatMessage::system(ConversationAutonomyEngine::system_prompt()),
            LlmChatMessage::user(ConversationAutonomyEngine::initial_user_prompt(&input)),
        ];

        // 累计所有轮次的工具执行结果（用于 receipt 构建）。
        let mut all_tool_results: Vec<crate::conversation::AgentXConversationToolResult> = Vec::new();
        // 与 im_conversation 一致的死循环检测签名。
        let mut prev_call_signature: Option<String> = None;
        let mut final_reply = String::new();

        for _turn in 0..MAX_AGENTIC_TURNS {
            let comp = client
                .complete_chat(&messages, &tool_catalog)
                .await
                .map_err(|error| {
                    RuntimeError::Io(std::io::Error::new(
                        std::io::ErrorKind::Other,
                        error.to_string(),
                    ))
                })?;

            if comp.tool_calls.is_empty() {
                // 模型已给出最终文本回复，退出 agentic loop。
                final_reply = comp.content.clone();
                break;
            }

            // 死循环检测（同 im_conversation call_signature 算法）。
            let call_sig: String = comp.tool_calls.iter()
                .map(|c| format!("{}:{}", c.name, c.arguments))
                .collect::<Vec<_>>()
                .join("|");
            if prev_call_signature.as_deref() == Some(&call_sig) {
                tracing::warn!(
                    task_id = %task.task_id,
                    "platform agentic loop: identical tool_calls two turns in a row — breaking"
                );
                final_reply = if comp.content.trim().is_empty() {
                    "（工具循环已终止，请稍后重试或换一种方式）".to_string()
                } else {
                    comp.content.clone()
                };
                break;
            }
            prev_call_signature = Some(call_sig);

            // 审批门：任何需要审批的工具调用立即停止 loop，返回 approval_required 收据。
            let pending_approval: Vec<&NativeToolCall> = comp.tool_calls
                .iter()
                .filter(|c| crate::conversation::requires_approval_for_native_call(&c.name))
                .collect();
            if !pending_approval.is_empty() {
                let tool_names: Vec<&str> = pending_approval.iter().map(|c| c.name.as_str()).collect();
                final_reply = format!(
                    "以下工具需要审批才能执行：{}。请确认后继续。",
                    tool_names.join("、")
                );
                // 将 approval_required 工具结果记入 all_tool_results。
                for c in &pending_approval {
                    all_tool_results.push(crate::conversation::AgentXConversationToolResult {
                        tool_name: c.name.clone(),
                        status: "approval_required".to_string(),
                        output: serde_json::json!({"approval_required": true}),
                        evidence_refs: vec!["policy_decision".to_string()],
                        error: Some("approval required before executing this tool".to_string()),
                    });
                }
                break;
            }

            // 将 assistant 带工具调用的消息追加到历史。
            messages.push(LlmChatMessage::assistant_with_tool_calls(
                comp.content.clone(),
                comp.tool_calls.clone(),
            ));

            // execute_tool 已迁 async，直接 await（无需 spawn_blocking）。
            for call in &comp.tool_calls {
                let call_name = call.name.clone();
                let call_args = call.arguments.clone();
                let call_id = call.id.clone();
                let executor_clone = SystemAgentXToolExecutor::new(agin, self.storage_path.clone());
                let result = executor_clone.execute_tool(&call_name, &call_args).await;
                let result_json = serde_json::to_string(&result.output)
                    .unwrap_or_else(|_| "{}".to_string());
                messages.push(LlmChatMessage::tool_result(call_id, result_json));
                all_tool_results.push(result);
            }
        }

        if final_reply.is_empty() {
            tracing::warn!(
                task_id = %task.task_id,
                max_turns = MAX_AGENTIC_TURNS,
                "platform agentic loop: turn limit reached without text reply"
            );
            // 保底①：禁工具收尾调用——让模型基于已执行工具结果直接总结（与 im_conversation 同款）。
            messages.push(LlmChatMessage::user(
                crate::conversation::AGENTIC_WRAP_UP_PROMPT.to_string(),
            ));
            match client.complete_chat(&messages, &[]).await {
                Ok(comp) if !comp.content.trim().is_empty() => {
                    final_reply = comp.content.trim().to_string();
                    tracing::info!(
                        task_id = %task.task_id,
                        "platform agentic loop: wrap-up reply without tools succeeded"
                    );
                }
                Ok(_) => {
                    tracing::warn!(
                        task_id = %task.task_id,
                        "platform agentic loop: wrap-up returned empty content"
                    );
                }
                Err(e) => {
                    tracing::warn!(
                        task_id = %task.task_id,
                        error = %e,
                        "platform agentic loop: wrap-up call failed"
                    );
                }
            }
            // 保底②：收尾也失败 → 工具执行摘要兜底（不再只丢一句「缩短任务范围」）。
            if final_reply.is_empty() {
                final_reply = crate::conversation::tool_loop_exhausted_fallback(
                    &all_tool_results,
                    MAX_AGENTIC_TURNS,
                );
            }
        }

        // 构建 AgentXConversationModelOutput（receipt 下游需要此结构）。
        // tool_calls 从 all_tool_results 映射回来（仅记录 tool_name+args，receipt 已有 results）。
        let synthetic_tool_calls: Vec<AgentXConversationToolCall> = all_tool_results
            .iter()
            .map(|r| AgentXConversationToolCall {
                tool_name: r.tool_name.clone(),
                args: serde_json::Value::Null,
            })
            .collect();
        let approval_required = all_tool_results
            .iter()
            .any(|r| r.status == "approval_required");
        let final_output = AgentXConversationModelOutput {
            reply_text: final_reply.trim().to_string(),
            risk_level: if approval_required { "high".to_string() } else { "low".to_string() },
            approval_required,
            tool_calls: synthetic_tool_calls,
            next_actions: vec![],
        };
        let mut receipt = ConversationAutonomyEngine::receipt_from_model_output_and_tool_results(
            &input,
            final_output,
            all_tool_results,
        )
        .map_err(|error| {
            RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                error.to_string(),
            ))
        })?;

        // B2.7：把 conversation receipt 里的语义 evidence_refs 标签持久化为真实
        // `DeliveryEvidence` 记录，并将 evidence_id 追加到 receipt.evidence_refs。
        // 修复 P2 缺口"evidence_refs 是字符串标签非实际记录"。
        let agin_for_evidence = self.read_agin_from_identity();
        let version_for_evidence = env!("CARGO_PKG_VERSION").to_string();
        let publisher =
            crate::evidence::LocalLoggingEvidencePublisher::new(self.storage_path.clone());
        let mut persisted_ids = Vec::new();
        let original_tags = receipt.evidence_refs.clone();
        for tag in &original_tags {
            let evidence_type = match tag.as_str() {
                "model_decision" => EvidenceType::SafetyDecision,
                "runtime_receipt" => EvidenceType::RuntimeStatus,
                "policy_decision" => EvidenceType::SafetyDecision,
                _ => continue, // 未知 tag 保留原值，不生成假记录
            };
            let evidence = DeliveryEvidence::new(
                evidence_type,
                &agin_for_evidence,
                &version_for_evidence,
                &format!("conversation evidence: {tag}"),
                serde_json::json!({
                    "tag": tag,
                    "correlation_id": receipt.correlation_id,
                    "risk_level": receipt.risk_level,
                    "approval_required": receipt.approval_required,
                }),
            );
            persisted_ids.push(evidence.evidence_id.clone());
            publisher.publish(&evidence);
        }
        if !persisted_ids.is_empty() {
            // 把 evidence_id 追加到 refs（保留原 tag 不破坏现有 IM 渲染逻辑）
            for id in persisted_ids {
                if !receipt.evidence_refs.contains(&id) {
                    receipt.evidence_refs.push(id);
                }
            }
        }

        serde_json::to_value(receipt).map_err(RuntimeError::Serde)
    }

    // EOS 数据面退役：本地命令执行保留，EOS ack/receipt 上报已删（platform_client 参数移除）。
    fn execute_next_command(
        &self,
        cmd_mgr: &mut CommandManager,
        _agin: &str,
    ) -> Result<Option<CommandResult>, crate::command::CommandError> {
        if let Some(command) = cmd_mgr.running_commands().first().cloned() {
            if matches!(
                command.command_type,
                CommandType::AgentXLlmConfigure | CommandType::AgentXLlmComplete
            ) {
                let started = std::time::Instant::now();
                let payload = serde_json::from_str::<serde_json::Value>(&command.payload)
                    .unwrap_or_else(|_| serde_json::json!({}));
                let execution = match command.command_type {
                    CommandType::AgentXLlmConfigure => {
                        self.execute_agentx_llm_configure_task(&command.command_id, &payload)
                    }
                    CommandType::AgentXLlmComplete => {
                        self.execute_agentx_llm_complete_task(&command.command_id, &payload)
                    }
                    _ => unreachable!("matches! above restricts LLM command types"),
                };
                match execution {
                    Ok(value) => {
                        let stdout = Self::sanitize_json_for_local_persistence(&value).to_string();
                        let command_result =
                            CommandResult::success(&stdout, started.elapsed().as_millis() as u64);
                        cmd_mgr.complete_running(&command.command_id, command_result.clone())?;
                        return Ok(Some(command_result));
                    }
                    Err(error) => {
                        let redacted_error = Self::redact_sensitive_text(&error.to_string());
                        cmd_mgr.fail_running(&command.command_id, &redacted_error)?;
                        return Err(crate::command::CommandError::ExecutionFailed(
                            redacted_error,
                        ));
                    }
                }
            }
        }

        // EOS 数据面退役：本地执行下一条命令，不再向 EOS ack_command 上报回执。
        cmd_mgr.execute_next()
    }

    fn heartbeat_with_task_count(
        &self,
        agin: &str,
        instance_id: &str,
        task_count: u32,
    ) -> HeartbeatPayload {
        let mut heartbeat = self.heartbeat(agin, instance_id);
        heartbeat.task_count = task_count;
        heartbeat
    }

    fn record_runtime_state(
        &self,
        sync_mgr: &mut StateSyncManager,
        heartbeat: &HeartbeatPayload,
        runtime_mode: RuntimeMode,
    ) {
        if let Ok(value) = serde_json::to_string(heartbeat) {
            sync_mgr.set_local(
                "runtime.heartbeat",
                StateCategory::Health,
                &value,
                "runtime",
            );
        }
        sync_mgr.set_local(
            "runtime.mode",
            StateCategory::Config,
            &format!("{:?}", runtime_mode).to_lowercase(),
            "runtime",
        );
        let _ = sync_mgr.save_state();
    }

    fn sanitize_json_for_local_persistence(value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(map) => serde_json::Value::Object(
                map.iter()
                    .map(|(key, value)| {
                        if Self::is_sensitive_key(key) {
                            if key.eq_ignore_ascii_case("credential_ref")
                                && value
                                    .as_str()
                                    .map(Self::is_safe_controlled_secret_ref)
                                    .unwrap_or(false)
                            {
                                (key.clone(), value.clone())
                            } else {
                                (
                                    key.clone(),
                                    serde_json::Value::String("[redacted]".to_string()),
                                )
                            }
                        } else {
                            (
                                key.clone(),
                                Self::sanitize_json_for_local_persistence(value),
                            )
                        }
                    })
                    .collect(),
            ),
            serde_json::Value::Array(items) => serde_json::Value::Array(
                items
                    .iter()
                    .map(Self::sanitize_json_for_local_persistence)
                    .collect(),
            ),
            _ => value.clone(),
        }
    }

    fn is_safe_controlled_secret_ref(value: &str) -> bool {
        value.starts_with("enterprise-os://")
            || value.starts_with("vault:")
            || value.starts_with("secret:")
    }

    /// T3-3 测试辅助：暴露 is_safe_controlled_secret_ref 供 test 验证旧守卫语义。
    /// 证明旧守卫是 vault-only 的（明文路径不通过），从而验证 T3-3 修复的必要性。
    #[cfg(test)]
    pub fn is_safe_controlled_secret_ref_for_test(value: &str) -> bool {
        Self::is_safe_controlled_secret_ref(value)
    }

    fn materialized_llm_credential_ref(
        &self,
        credential_ref: &str,
    ) -> Result<(String, &'static str), RuntimeError> {
        // T3-3 no-master-key：LLM 配置唯一源 = llm.json 明文 sidecar（api_key 直接存明文）。
        // 任何 credential_ref 引用路径（vault:/enterprise-os://secret: 或其他）都是遗留路径，
        // 已全面停用——LLM key 由 llm.json sidecar 直接提供，不经 credential_ref 物化。
        // 返回明确诊断错误，指引用户走唯一合法路径（setup 命令写 llm.json）。
        let _ = credential_ref;
        Err(RuntimeError::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "credential_missing: credential_ref 路径已停用（no-master-key）；\nLLM key 唯一来源 = AGENTX_HOME/llm.json 明文 sidecar，请通过 `agentx setup` 或 `agentx llm configure` 写入",
        )))
    }

    fn is_sensitive_key(key: &str) -> bool {
        let normalized = key.to_ascii_lowercase();
        if matches!(
            normalized.as_str(),
            "max_tokens" | "max_output_tokens" | "completion_tokens" | "prompt_tokens"
        ) {
            return false;
        }
        normalized.contains("token")
            || normalized.contains("secret")
            || normalized.contains("api_key")
            || normalized.contains("apikey")
            || normalized.contains("password")
            || normalized.contains("credential")
            || normalized.contains("authorization")
    }

    fn redact_sensitive_text(value: &str) -> String {
        let lower = value.to_ascii_lowercase();
        if [
            "token",
            "secret",
            "api_key",
            "apikey",
            "password",
            "credential",
            "authorization",
            "bearer",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
        {
            "[redacted sensitive runtime error]".to_string()
        } else {
            value.to_string()
        }
    }

    // 对话错误分类：EOS poll 退役后无 lib 调用方，保留供 IM/自驱对话路径复用。
    #[allow(dead_code)]
    fn runtime_error_code(error: &RuntimeError) -> &'static str {
        let text = error.to_string();
        if text.contains("llm_not_configured") {
            "llm_not_configured"
        } else if text.contains("model_output_invalid") {
            "model_output_invalid"
        } else {
            "agentx_conversation_failed"
        }
    }

    fn persist_runtime_error(&self, kind: &str, error: &str) {
        let ev_path = self.storage_path.join("evidence").join(format!(
            "{}-{}.json",
            kind,
            Utc::now().timestamp_millis()
        ));
        let _ = std::fs::create_dir_all(ev_path.parent().unwrap());
        let payload = serde_json::json!({
            "kind": kind,
            "error": Self::redact_sensitive_text(error),
            "observed_at": Utc::now(),
        });
        let _ = std::fs::write(
            ev_path,
            serde_json::to_string_pretty(&payload).unwrap_or_default(),
        );
    }

    async fn process_task(&self, task_path: &std::path::Path) -> Result<(), RuntimeError> {
        let data = std::fs::read_to_string(task_path).map_err(|e| RuntimeError::Io(e))?;
        let task: serde_json::Value = serde_json::from_str(&data).map_err(|e| {
            RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            ))
        })?;

        let task_id = task
            .get("task_id")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        let task_type = task
            .get("task_type")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        let payload = task
            .get("payload")
            .cloned()
            .unwrap_or(serde_json::Value::Null);

        // F6: 任务入口生成 / 继承 trace_id。
        // 上游 task 文件如带 trace_id，作为 parent；否则新生 root trace。
        let upstream_trace = task
            .get("trace_id")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let trace = crate::trace::TraceContext::from_upstream(upstream_trace, "local_task_file");
        tracing::info!(
            target = "agentx.trace",
            trace_id = %trace.trace_id,
            parent_trace_id = ?trace.parent_trace_id,
            task_id,
            task_type,
            "dispatch begin",
        );

        let agin = self.read_agin_from_identity();
        // B1.5: policy gate 在所有 dispatch 之前；reject 路径走统一的 evidence + rejection JSON。
        // F6: 把 trace context 传入 reject 路径，evidence 携带 trace_id 便于查询整条链。
        if let Some(reject_reason) = Self::gate_runtime_task_type(task_type) {
            return self
                .reject_task_by_policy_with_trace(
                    task_id,
                    task_type,
                    reject_reason,
                    task_path,
                    Some(&trace),
                )
                .map(|_| ());
        }
        let result = match self.execute_skill_kernel_for_task(task_id, task_type, &payload, &agin).await {
            Ok(Some(receipt)) if Self::skill_receipt_success(receipt.status) => {
                serde_json::to_value(receipt).map_err(RuntimeError::Serde)
            }
            Ok(Some(receipt)) => Err(Self::runtime_io_error(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "skill execution status {:?} for task {}",
                    receipt.status, task_id
                ),
            )),
            Ok(None) => match task_type {
                "diagnostic" => self.execute_diagnostic_task(task_id, &payload),
                "health_check" => self.execute_health_check_task(task_id, &payload),
                "config_update" => self.execute_config_update_task(task_id, &payload),
                "agentx.llm.configure" | "llm.configure" => {
                    self.execute_agentx_llm_configure_task(task_id, &payload)
                }
                "agentx.llm.complete" | "llm.complete" => {
                    self.execute_agentx_llm_complete_task(task_id, &payload)
                }
                "natural_language.run" | "nl.run" => {
                    self.execute_natural_language_run_task(task_id, &payload)
                }
                _ => self.execute_unknown_task(task_id, task_type, &payload),
            },
            Err(error) => Err(error),
        };

        let done_dir = self.storage_path.join("tasks").join(match &result {
            Ok(_) => "completed",
            Err(_) => "failed",
        });
        let _ = std::fs::create_dir_all(&done_dir);
        let done_path = done_dir.join(task_path.file_name().unwrap_or_default());
        let mut result_data = serde_json::json!({
            "task_id": task_id,
            "task_type": task_type,
            "result": result.as_ref().cloned().unwrap_or_else(|e| serde_json::json!({
                "error": e.to_string(),
                "evidence_refs": ["runtime_receipt"],
            })),
            "completed_at": Utc::now().to_rfc3339(),
        });
        // F6: 把 trace_id 注入归档 task 文件顶层，便于 audit 时关联 evidence 链
        trace.inject_into(&mut result_data);
        let _ = std::fs::write(
            &done_path,
            serde_json::to_string_pretty(&result_data).unwrap_or_default(),
        );
        let _ = std::fs::remove_file(task_path);

        // 🔴 D-11 学习闭环接通（process_task 路径末尾）：从任务执行结果构建合成 1 步
        // ExecutionTrace（action=task_type·success=result.is_ok()）并记一次学习结果。
        // 任务级轨迹通常单步·extract_skill 需 ≥2 步才抽技能·故主要产 evidence（失败/部分）。
        // best-effort·失败不崩·不影响任务归档返回。
        {
            let success = result.is_ok();
            let now_ts = chrono::Utc::now().timestamp_millis().max(0) as u64;
            let trace = crate::learning_loop::ExecutionTrace {
                trace_id: format!("process_task_{task_id}_{now_ts}"),
                task_id: task_id.to_string(),
                agent_id: agin.clone(),
                steps: vec![crate::learning_loop::ExecutionStep {
                    step_id: format!("{task_id}-0"),
                    order: 1,
                    action: task_type.to_string(),
                    duration_ms: 0,
                    success,
                    skill_id: None,
                }],
                result: if success {
                    crate::learning_loop::ExecutionResult::Success
                } else {
                    crate::learning_loop::ExecutionResult::Failure
                },
                total_time_ms: 0,
                tools_used: vec![task_type.to_string()],
                skills_used: Vec::new(),
                timestamp_ms: now_ts,
            };
            self.record_learning_outcome(&trace, "process_task");
        }

        result.map(|_| ())
    }

    /// N2：把多个语义标签合并写成一条 `DeliveryEvidence` 持久化记录，返回 evidence_id。
    ///
    /// 调用方把返回的 ID 追加到 receipt body 的 `evidence_refs` 数组，IM 端可通过
    /// `EvidenceStore::load_evidence(id)` 拉完整记录（B4 接 IM HTTP 上报后真实可消费）。
    ///
    /// 单条 evidence 合并多个 tag 避免高频 task（diagnostic / health_check）产生
    /// storage explosion。失败 → tracing::warn + 返回 None（evidence 是审计旁路不阻断主链）。
    fn persist_dispatch_evidence_consolidated(
        &self,
        task_id: &str,
        evidence_type: EvidenceType,
        semantic_tags: &[&str],
        extra_payload: serde_json::Value,
    ) -> Option<String> {
        let agin = self.read_agin_from_identity();
        let version = env!("CARGO_PKG_VERSION").to_string();
        let payload = serde_json::json!({
            "task_id": task_id,
            "tags": semantic_tags,
            "extra": extra_payload,
        });
        let evidence = DeliveryEvidence::new(
            evidence_type,
            &agin,
            &version,
            &format!("dispatch evidence for task {task_id}"),
            payload,
        );
        let evidence_id = evidence.evidence_id.clone();
        match EvidenceStore::new(self.storage_path.clone()).save_evidence(&evidence) {
            Ok(()) => Some(evidence_id),
            Err(error) => {
                tracing::warn!(
                    target = "agentx.evidence.dispatch",
                    task_id,
                    error = %error,
                    "failed to persist dispatch evidence",
                );
                None
            }
        }
    }

    fn execute_diagnostic_task(
        &self,
        task_id: &str,
        _payload: &serde_json::Value,
    ) -> Result<serde_json::Value, RuntimeError> {
        let agin = self.read_agin_from_identity();
        let report = self.run_health_checks(&agin);
        let evidence_id = self.persist_dispatch_evidence_consolidated(
            task_id,
            EvidenceType::RuntimeStatus,
            &["runtime_diagnostic", "host_self_check"],
            serde_json::json!({
                "overall_status": format!("{:?}", report.overall_status),
                "checks_count": report.checks.len(),
            }),
        );
        let mut evidence_refs: Vec<String> = vec![
            "runtime_diagnostic".to_string(),
            "host_self_check".to_string(),
        ];
        if let Some(id) = evidence_id {
            evidence_refs.push(id);
        }
        Ok(serde_json::json!({
            "task_id": task_id,
            "diagnostic": {
                "overall_status": format!("{:?}", report.overall_status),
                "checks_count": report.checks.len(),
                "healthy_count": report.checks.iter().filter(|c| c.status == HealthStatus::Healthy).count(),
            },
            "evidence_refs": evidence_refs,
        }))
    }

    fn execute_health_check_task(
        &self,
        task_id: &str,
        _payload: &serde_json::Value,
    ) -> Result<serde_json::Value, RuntimeError> {
        let agin = self.read_agin_from_identity();
        let report = self.run_health_checks_with_network(&agin);
        let evidence_id = self.persist_dispatch_evidence_consolidated(
            task_id,
            EvidenceType::HealthReport,
            &["health_check", "network_probe"],
            serde_json::json!({
                "overall_status": format!("{:?}", report.overall_status),
                "checks_count": report.checks.len(),
            }),
        );
        let mut evidence_refs: Vec<String> =
            vec!["health_check".to_string(), "network_probe".to_string()];
        if let Some(id) = evidence_id {
            evidence_refs.push(id);
        }
        Ok(serde_json::json!({
            "task_id": task_id,
            "health": {
                "overall_status": format!("{:?}", report.overall_status),
                "checks": report.checks.iter().map(|c| serde_json::json!({
                    "name": c.name,
                    "status": format!("{:?}", c.status),
                })).collect::<Vec<_>>(),
            },
            "evidence_refs": evidence_refs,
        }))
    }

    fn config_update_allowed_key(key: &str) -> bool {
        matches!(key, "task_poll_interval_ms" | "webhook_port" | "log_level")
    }

    fn execute_config_update_task(
        &self,
        task_id: &str,
        payload: &serde_json::Value,
    ) -> Result<serde_json::Value, RuntimeError> {
        let config_path = self.storage_path.join("config").join("agent.config.json");
        if !config_path.exists() {
            return Err(RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "config file not found",
            )));
        }
        let data = std::fs::read_to_string(&config_path).map_err(RuntimeError::Io)?;
        let mut config: serde_json::Value = serde_json::from_str(&data).map_err(|e| {
            RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            ))
        })?;

        let updates = payload.as_object().ok_or_else(|| {
            RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "config_update payload must be an object",
            ))
        })?;
        let mut applied_fields = Vec::new();
        let mut blocked_fields = Vec::new();
        for (key, value) in updates {
            if Self::config_update_allowed_key(key) {
                config[key] = value.clone();
                applied_fields.push(key.clone());
            } else {
                blocked_fields.push(key.clone());
            }
        }
        if !blocked_fields.is_empty() {
            blocked_fields.sort();
            return Err(RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "config_update contains high-risk fields requiring approval: {}",
                    blocked_fields.join(",")
                ),
            )));
        }

        let updated = serde_json::to_string_pretty(&config).map_err(|e| {
            RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            ))
        })?;
        std::fs::write(&config_path, updated).map_err(RuntimeError::Io)?;
        applied_fields.sort();

        Ok(serde_json::json!({
            "task_id": task_id,
            "config_update": "applied",
            "applied_fields": applied_fields,
            "blocked_fields": [],
        }))
    }

    fn execute_agentx_llm_configure_task(
        &self,
        task_id: &str,
        payload: &serde_json::Value,
    ) -> Result<serde_json::Value, RuntimeError> {
        let config_path = self.storage_path.join("config").join("agent.config.json");
        if !config_path.exists() {
            return Err(RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "config file not found",
            )));
        }
        let data = std::fs::read_to_string(&config_path).map_err(RuntimeError::Io)?;
        let mut config: serde_json::Value = serde_json::from_str(&data).map_err(|error| {
            RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                error.to_string(),
            ))
        })?;
        let object = payload.as_object().ok_or_else(|| {
            RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "agentx.llm.configure payload must be an object",
            ))
        })?;
        if object
            .get("api_key_plaintext")
            .and_then(|value| value.as_str())
            .is_some_and(|value| !value.trim().is_empty())
        {
            return Err(RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "secret_handoff_not_configured: plaintext model provider keys are not accepted by runtime task payload",
            )));
        }
        let provider = object
            .get("provider_id")
            .or_else(|| object.get("provider"))
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                RuntimeError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "provider_id is required",
                ))
            })?;
        if !agentx_llm_provider_supported(provider) {
            return Err(RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("unsupported model provider: {provider}"),
            )));
        }
        let model = object
            .get("model")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                RuntimeError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "model is required",
                ))
            })?;
        let base_url = object
            .get("base_url")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                RuntimeError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "base_url is required",
                ))
            })?;
        if !agentx_llm_base_url_allowed(base_url) {
            return Err(RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "base_url must use https or loopback http",
            )));
        }
        // T3-3: credential_ref フィールドの存在確認のみ（前缀格式不再校验）。
        // is_safe_controlled_secret_ref 门（vault:/enterprise-os://secret: 前缀要求）已删除：
        // 旧门与 materialized_llm_credential_ref 死逻辑组成双封死——任何输入都无法通过。
        // 现在直接走 materialized_llm_credential_ref，它统一返回清晰的 credential_missing
        // 错误，指引用户通过 llm.json sidecar 配置（no-master-key 唯一合法路径）。
        let credential_ref = object
            .get("credential_ref")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                RuntimeError::Io(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "credential_missing: credential_ref is required",
                ))
            })?;
        let (runtime_credential_ref, credential_handoff_state) =
            self.materialized_llm_credential_ref(credential_ref)?;
        let max_tokens = object
            .get("max_tokens")
            .and_then(|value| value.as_u64())
            .unwrap_or(4096)
            .min(u32::MAX as u64);
        // LlmEndpoint 格式：protocol 字段（三值 snake_case）取代旧 provider 字符串。
        // provider_id 仍从 task payload 读取（wire 格式不变），写入 agent.config.json 时映射为 protocol。
        let protocol_label = provider_id_to_protocol_label(provider);
        config["llm"] = serde_json::json!({
            "protocol": protocol_label,
            "model": model,
            "base_url": base_url,
            "max_tokens": max_tokens,
            "api_key": runtime_credential_ref,
        });
        let updated = serde_json::to_string_pretty(&config).map_err(|error| {
            RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                error.to_string(),
            ))
        })?;
        std::fs::write(&config_path, updated).map_err(RuntimeError::Io)?;
        // N2: 把语义标签 ["agentx_model_config", "runtime_receipt"] 升级为真实
        // DeliveryEvidence 记录；保留原标签便于 IM 端 SafetyDecision tone 渲染。
        let evidence_id = self.persist_dispatch_evidence_consolidated(
            task_id,
            EvidenceType::SafetyDecision,
            &["agentx_model_config", "runtime_receipt"],
            serde_json::json!({
                "provider_id": &provider,
                "model": &model,
                "credential_state": "configured",
            }),
        );
        let mut evidence_refs: Vec<String> = vec![
            "agentx_model_config".to_string(),
            "runtime_receipt".to_string(),
        ];
        if let Some(id) = evidence_id {
            evidence_refs.push(id);
        }
        Ok(serde_json::json!({
            "task_id": task_id,
            "llm_config": "applied",
            "provider_id": provider,
            "model": model,
            "base_url": base_url,
            "credential_state": "configured",
            "credential_ref": credential_ref,
            "runtime_credential_ref": runtime_credential_ref,
            "credential_handoff_state": credential_handoff_state,
            "evidence_refs": evidence_refs,
        }))
    }

    fn execute_agentx_llm_complete_task(
        &self,
        task_id: &str,
        payload: &serde_json::Value,
    ) -> Result<serde_json::Value, RuntimeError> {
        let object = payload.as_object().ok_or_else(|| {
            RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "agentx.llm.complete payload must be an object",
            ))
        })?;
        if object
            .get("api_key_plaintext")
            .and_then(|value| value.as_str())
            .is_some_and(|value| !value.trim().is_empty())
        {
            return Err(RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "secret_handoff_not_configured: plaintext model provider keys are not accepted by runtime task payload",
            )));
        }
        let provider = object
            .get("provider_id")
            .or_else(|| object.get("provider"))
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                RuntimeError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "provider_id is required",
                ))
            })?;
        if !agentx_llm_provider_supported(provider) {
            return Err(RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("unsupported model provider: {provider}"),
            )));
        }
        let model = object
            .get("model")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                RuntimeError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "model is required",
                ))
            })?;
        let base_url = object
            .get("base_url")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                RuntimeError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "base_url is required",
                ))
            })?;
        if !agentx_llm_base_url_allowed(base_url) {
            return Err(RuntimeError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "base_url must use https or loopback http",
            )));
        }
        // T3-3: 同 execute_agentx_llm_configure_task，删除 is_safe_controlled_secret_ref
        // 死门——该前缀检查与 materialized_llm_credential_ref 构成双封死矛盾逻辑，已清理。
        let credential_ref = object
            .get("credential_ref")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                RuntimeError::Io(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "credential_missing: credential_ref is required",
                ))
            })?;
        let prompt = object
            .get("prompt")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                RuntimeError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "prompt is required",
                ))
            })?;
        let max_tokens = object
            .get("max_tokens")
            .and_then(|value| value.as_u64())
            .unwrap_or(1024)
            .min(u32::MAX as u64);
        let policy_gate = serde_json::json!({
            "decision": "allow_fake_or_configured_provider",
            "requires_approval": false,
            "risk_level": "L2",
            "secret_boundary": "credential_ref_only",
        });
        let output_text = if matches!(
            provider.trim().to_ascii_lowercase().as_str(),
            "fake_provider" | "local_test_provider"
        ) {
            format!("fixture completion for task {task_id}: {}", prompt)
        } else {
            let (runtime_credential_ref, _credential_handoff_state) =
                self.materialized_llm_credential_ref(credential_ref)?;
            format!(
                "provider dispatch prepared for {provider}/{model} using {runtime_credential_ref}"
            )
        };
        // N2: 把 llm.complete 字符串标签升级为真实 evidence 记录
        let evidence_id = self.persist_dispatch_evidence_consolidated(
            task_id,
            EvidenceType::SafetyDecision,
            &["policy_decision", "execution_receipt", "audit_evidence"],
            serde_json::json!({
                "provider_id": &provider,
                "model": &model,
                "max_tokens": max_tokens,
            }),
        );
        let mut evidence_refs: Vec<String> = vec![
            "policy_decision".to_string(),
            "execution_receipt".to_string(),
            "audit_evidence".to_string(),
        ];
        if let Some(id) = evidence_id {
            evidence_refs.push(id);
        }
        Ok(serde_json::json!({
            "task_id": task_id,
            "capability_id": "agentx.llm.complete",
            "provider_id": provider,
            "model": model,
            "base_url": base_url,
            "credential_ref": credential_ref,
            "max_tokens": max_tokens,
            "policy_gate": policy_gate,
            "receipt": {
                "status": "succeeded",
                "output_text": output_text,
                "plaintext_persisted": false,
            },
            "evidence_refs": evidence_refs,
        }))
    }

    fn execute_natural_language_run_task(
        &self,
        task_id: &str,
        payload: &serde_json::Value,
    ) -> Result<serde_json::Value, RuntimeError> {
        let input = serde_json::from_value::<NaturalLanguageRunInput>(payload.clone())
            .or_else(|_| {
                let text = payload
                    .get("input")
                    .or_else(|| payload.get("text"))
                    .or_else(|| payload.get("prompt"))
                    .and_then(|value| value.as_str())
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        serde_json::Error::io(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "natural language input is required",
                        ))
                    })?;
                Ok(NaturalLanguageRunInput {
                    run_id: payload
                        .get("run_id")
                        .and_then(|value| value.as_str())
                        .unwrap_or(task_id)
                        .to_string(),
                    input: text.to_string(),
                    context: payload
                        .get("context")
                        .cloned()
                        .unwrap_or_else(|| serde_json::json!({})),
                    principal: payload
                        .get("principal")
                        .cloned()
                        .and_then(|value| serde_json::from_value::<PrincipalRef>(value).ok())
                        .unwrap_or_else(|| PrincipalRef {
                            principal_id: "runtime-local-operator".to_string(),
                            principal_type: PrincipalType::Agent,
                        }),
                    allowed_capabilities: payload
                        .get("allowed_capabilities")
                        .and_then(|value| value.as_array())
                        .map(|values| {
                            values
                                .iter()
                                .filter_map(|value| value.as_str().map(str::to_string))
                                .collect::<Vec<_>>()
                        })
                        .filter(|values| !values.is_empty())
                        .unwrap_or_else(|| vec!["agentx.llm.complete".to_string()]),
                    risk_profile: payload
                        .get("risk_profile")
                        .and_then(|value| value.as_str())
                        .unwrap_or("low")
                        .to_string(),
                    plan_mode: payload
                        .get("plan_mode")
                        .and_then(|value| value.as_str())
                        .unwrap_or("deterministic")
                        .to_string(),
                    approval_requirement: payload
                        .get("approval_requirement")
                        .and_then(|value| value.as_str())
                        .unwrap_or("auto_for_read_only")
                        .to_string(),
                })
            })
            .map_err(|error: serde_json::Error| {
                RuntimeError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    error.to_string(),
                ))
            })?;
        let plan = NaturalLanguageExecutionKernel::plan(input.clone());
        let receipt = NaturalLanguageExecutionKernel::execute_read_only_plan(&input.input, &plan);
        Ok(serde_json::json!({
            "task_id": task_id,
            "capability_id": "natural_language.run",
            "run_id": input.run_id,
            "original_natural_language": input.input,
            "plan": plan,
            "receipt": receipt,
            "policy_gate": {
                "decision": if receipt.approval_required { "approval_required" } else { "allow_read_only_with_receipt" },
                "requires_approval": receipt.approval_required,
                "risk_profile": input.risk_profile,
                "plan_mode": input.plan_mode,
            },
            "evidence_refs": receipt.audit_evidence_refs,
        }))
    }

    /// 由 policy gate 触发的拒绝路径：写 TaskRejected evidence + 把任务文件归档到 failed 目录。
    /// EOS poll 退役后此 no-trace 包装无调用方（保留对称 API；带 trace 版仍在本地任务路径用）。
    #[allow(dead_code)]
    fn reject_task_by_policy(
        &self,
        task_id: &str,
        task_type: &str,
        reason: crate::policy::RejectReason,
        task_path: &std::path::Path,
    ) -> Result<serde_json::Value, RuntimeError> {
        self.reject_task_by_policy_with_trace(task_id, task_type, reason, task_path, None)
    }

    /// F6: 带 trace_id 的 reject 路径（process_task 直接调本方法以保留 trace）。
    fn reject_task_by_policy_with_trace(
        &self,
        task_id: &str,
        task_type: &str,
        reason: crate::policy::RejectReason,
        task_path: &std::path::Path,
        trace: Option<&crate::trace::TraceContext>,
    ) -> Result<serde_json::Value, RuntimeError> {
        let agin = self.read_agin_from_identity();
        let version = env!("CARGO_PKG_VERSION").to_string();

        let mut rejection_body = serde_json::json!({
            "task_id": task_id,
            "task_type": task_type,
            "accepted": false,
            "result": "rejected",
            "reject_reason": reason,
            "im_tone": reason.im_tone(),
            "evidence_refs": ["task_rejected"],
        });
        if let Some(t) = trace {
            t.inject_into(&mut rejection_body);
        }

        if let Err(error) = EvidenceStore::new(self.storage_path.clone()).save_evidence(
            &DeliveryEvidence::new(
                EvidenceType::TaskRejected,
                &agin,
                &version,
                "AgentX runtime policy gate rejected task",
                rejection_body.clone(),
            ),
        ) {
            tracing::warn!(
                target = "agentx.policy",
                task_id,
                task_type,
                error = %error,
                "failed to persist TaskRejected evidence",
            );
        }

        let failed_dir = self.storage_path.join("tasks").join("failed");
        let _ = std::fs::create_dir_all(&failed_dir);
        let failed_path = failed_dir.join(task_path.file_name().unwrap_or_default());
        let archived = serde_json::json!({
            "task_id": task_id,
            "task_type": task_type,
            "result": rejection_body.clone(),
            "completed_at": Utc::now().to_rfc3339(),
        });
        let _ = std::fs::write(
            &failed_path,
            serde_json::to_string_pretty(&archived).unwrap_or_default(),
        );
        let _ = std::fs::remove_file(task_path);

        Ok(rejection_body)
    }

    /// 对 nl.run / skill / fall-through dispatch 调用 `ControlledCommandPolicy::classify_for_runtime`。
    ///
    /// 返回 `Some(RejectReason)` 表示应拒绝；`None` 表示放行。
    /// 修复此前 nl.run/skill 分支绕过 policy gate 的 P0 缺口。
    fn gate_runtime_task_type(task_type: &str) -> Option<crate::policy::RejectReason> {
        use crate::platform::{ControlledCommandDecision, ControlledCommandPolicy};
        use crate::policy::RejectReason;

        match ControlledCommandPolicy::classify_for_runtime(task_type) {
            ControlledCommandDecision::AllowLowRiskWithReceipt
            | ControlledCommandDecision::AllowOperatorAuthorizedWithReceipt => None,
            ControlledCommandDecision::RejectHighRiskRequiresApproval => {
                Some(RejectReason::RequiresApproval)
            }
            ControlledCommandDecision::RejectUnsupported => Some(RejectReason::UnsupportedTaskType),
        }
    }

    /// 拒绝未知 task_type，写 `TaskRejected` evidence。
    ///
    /// 此前返回 `acknowledged_no_handler` 软接受属于 P0 安全缺口（不留拒绝痕迹、
    /// 可被未知 task_type 探测 runtime 边界）。B1 起改为：
    /// 1. 构造 `RejectReason::UnsupportedTaskType` 结构化拒绝原因
    /// 2. 写入 `EvidenceType::TaskRejected` 本地证据
    /// 3. 返回 Ok 但 body 含 `accepted: false`，dispatcher 上层据此决定 receipt status
    ///
    /// 对齐 IM 设计宪法 §3a §6.4：拒绝必须可分类，IM 用 `grey` tone（unsupported）渲染。
    fn execute_unknown_task(
        &self,
        task_id: &str,
        task_type: &str,
        _payload: &serde_json::Value,
    ) -> Result<serde_json::Value, RuntimeError> {
        use crate::policy::RejectReason;

        let reason = RejectReason::UnsupportedTaskType;
        let agin = self.read_agin_from_identity();
        let version = env!("CARGO_PKG_VERSION").to_string();

        let evidence_payload = serde_json::json!({
            "task_id": task_id,
            "task_type": task_type,
            "reject_reason": reason,
            "im_tone": reason.im_tone(),
        });

        if let Err(error) =
            EvidenceStore::new(self.storage_path.clone()).save_evidence(&DeliveryEvidence::new(
                EvidenceType::TaskRejected,
                &agin,
                &version,
                "AgentX runtime rejected unsupported task_type",
                evidence_payload.clone(),
            ))
        {
            // Evidence 写入失败不应阻断 reject 流程，但要留 log 痕迹。
            tracing::warn!(
                target = "agentx.policy",
                task_id,
                task_type,
                error = %error,
                "failed to persist TaskRejected evidence",
            );
        }

        Ok(serde_json::json!({
            "task_id": task_id,
            "task_type": task_type,
            "accepted": false,
            "result": "rejected",
            "reject_reason": reason,
            "im_tone": reason.im_tone(),
            "evidence_refs": ["task_rejected"],
        }))
    }

    fn read_agin_from_identity(&self) -> String {
        let rel = std::path::Path::new("identity").join("identity.json");
        if let Some(data) = self.state_store.read_to_string(&rel) {
            if let Ok(id) = serde_json::from_str::<serde_json::Value>(&data) {
                return id
                    .get("agin")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
            }
        }
        String::new()
    }

    pub fn stop(&mut self) -> Result<(), RuntimeError> {
        use agentx_mechanism::process::Signal;
        if let Some(pid) = self.read_pidfile() {
            if Self::is_process_alive(pid) {
                self.process_control.signal(pid, Signal::Term);
                for _ in 0..10 {
                    if !Self::is_process_alive(pid) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
                if Self::is_process_alive(pid) {
                    self.process_control.signal(pid, Signal::Kill);
                }
            }
            self.remove_pidfile()?;
        } else if let Some(guard) = &self.process_guard {
            if Self::is_process_alive(guard.pid) {
                self.process_control.signal(guard.pid, Signal::Term);
            }
        }

        self.process_guard = None;
        self.started_at = None;
        self.save_state()?;
        Ok(())
    }

    pub fn status(&self) -> ShellStatus {
        if let Some(pid) = self.read_pidfile() {
            if Self::is_process_alive(pid) {
                ShellStatus::Idle
            } else {
                ShellStatus::Error
            }
        } else if let Some(guard) = &self.process_guard {
            if Self::is_process_alive(guard.pid) {
                ShellStatus::Idle
            } else {
                ShellStatus::Error
            }
        } else {
            ShellStatus::Error
        }
    }

    pub fn uptime(&self) -> Option<u64> {
        if let Some(guard) = &self.process_guard {
            Some((Utc::now() - guard.started_at).num_seconds() as u64)
        } else if let Some(state) = self.load_state_only() {
            state
                .started_at
                .map(|t| (Utc::now() - t).num_seconds() as u64)
        } else {
            None
        }
    }

    fn load_state_only(&self) -> Option<RuntimeShellState> {
        self.state_store
            .read_to_string(Self::state_rel())
            .and_then(|data| serde_json::from_str::<RuntimeShellState>(&data).ok())
    }

    pub fn heartbeat(&self, agin: &str, instance_id: &str) -> HeartbeatPayload {
        HeartbeatPayload {
            agin: agin.to_string(),
            instance_id: instance_id.to_string(),
            status: self.status(),
            uptime_seconds: self.uptime().unwrap_or(0),
            task_count: 0,
            memory_usage_bytes: None,
            last_task_at: None,
            sent_at: Utc::now(),
        }
    }

    pub fn observe_status(
        &self,
        agin: &str,
        instance_id: &str,
        version: &str,
    ) -> RuntimeStatusEvidence {
        let health = self.run_health_checks(agin);
        let state = self.load_state_only();
        let pid = self
            .read_pidfile()
            .or_else(|| self.process_guard.as_ref().map(|guard| guard.pid))
            .or_else(|| {
                state
                    .as_ref()
                    .and_then(|snapshot| snapshot.process_guard.as_ref().map(|guard| guard.pid))
            });
        let guard = self.process_guard.as_ref().or_else(|| {
            state
                .as_ref()
                .and_then(|snapshot| snapshot.process_guard.as_ref())
        });
        let started_at = guard
            .map(|guard| guard.started_at)
            .or_else(|| state.as_ref().and_then(|snapshot| snapshot.started_at));
        let alive = pid.map(Self::is_process_alive).unwrap_or(false);
        let process = RuntimeProcessSnapshot {
            pid,
            alive,
            started_at,
            uptime_seconds: if alive { self.uptime() } else { None },
            restart_count: guard.map(|guard| guard.restart_count).unwrap_or(0),
        };

        RuntimeStatusEvidence {
            agin: agin.to_string(),
            instance_id: instance_id.to_string(),
            version: version.to_string(),
            shell_status: self.status(),
            health_status: health.overall_status,
            process,
            last_heartbeat_at: None,
            observed_at: Utc::now(),
            checks: health.checks,
        }
    }

    pub fn persist_runtime_status_evidence(
        &self,
        agin: &str,
        instance_id: &str,
        version: &str,
    ) -> Result<RuntimeStatusEvidence, EvidenceError> {
        let status = self.observe_status(agin, instance_id, version);
        std::fs::create_dir_all(&self.storage_path)?;
        std::fs::write(
            self.storage_path.join("runtime_status.json"),
            serde_json::to_string_pretty(&status)?,
        )?;
        EvidenceStore::new(self.storage_path.clone()).save_evidence(&DeliveryEvidence::new(
            EvidenceType::RuntimeStatus,
            agin,
            version,
            "AGENT X runtime status observed",
            serde_json::to_value(&status)?,
        ))?;
        Ok(status)
    }

    pub fn run_health_checks(&self, agin: &str) -> HealthReport {
        let mut checks = Vec::new();

        let identity_path = self.storage_path.join("identity").join("identity.json");
        checks.push(HealthCheck {
            name: "identity".to_string(),
            status: if identity_path.exists() {
                HealthStatus::Healthy
            } else {
                HealthStatus::Unhealthy
            },
            message: if identity_path.exists() {
                "Identity file present".to_string()
            } else {
                "Identity file missing".to_string()
            },
            latency_ms: None,
            checked_at: Utc::now(),
        });

        let config_path = self.storage_path.join("config").join("agent.config.json");
        checks.push(HealthCheck {
            name: "config".to_string(),
            status: if config_path.exists() {
                HealthStatus::Healthy
            } else {
                HealthStatus::Unhealthy
            },
            message: if config_path.exists() {
                "Config file present".to_string()
            } else {
                "Config file missing".to_string()
            },
            latency_ms: None,
            checked_at: Utc::now(),
        });

        let shell_status = self.status();
        let process_pid = self
            .read_pidfile()
            .or_else(|| self.process_guard.as_ref().map(|guard| guard.pid));
        checks.push(HealthCheck {
            name: "process".to_string(),
            status: if shell_status == ShellStatus::Idle {
                HealthStatus::Healthy
            } else {
                HealthStatus::Unhealthy
            },
            message: if shell_status == ShellStatus::Idle {
                format!(
                    "Process running, pid: {}",
                    process_pid
                        .map(|pid| pid.to_string())
                        .unwrap_or_else(|| "unknown".to_string())
                )
            } else {
                "Process not running".to_string()
            },
            latency_ms: None,
            checked_at: Utc::now(),
        });

        let storage_path = self.storage_path.join("storage");
        checks.push(HealthCheck {
            name: "storage".to_string(),
            status: if storage_path.exists() {
                HealthStatus::Healthy
            } else {
                HealthStatus::Degraded
            },
            message: if storage_path.exists() {
                "Storage directory present".to_string()
            } else {
                "Storage directory missing".to_string()
            },
            latency_ms: None,
            checked_at: Utc::now(),
        });

        let overall = if checks.iter().any(|c| c.status == HealthStatus::Unhealthy) {
            HealthStatus::Unhealthy
        } else if checks.iter().any(|c| c.status == HealthStatus::Degraded) {
            HealthStatus::Degraded
        } else {
            HealthStatus::Healthy
        };

        HealthReport {
            agin: agin.to_string(),
            overall_status: overall,
            checks,
            uptime_seconds: self.uptime(),
            reported_at: Utc::now(),
        }
    }

    pub fn run_health_checks_with_network(&self, agin: &str) -> HealthReport {
        let mut report = self.run_health_checks(agin);

        let net_checker = NetworkHealthChecker::new();
        let net_report = net_checker.run_checks_sync();

        report.checks.push(HealthCheck {
            name: "network".to_string(),
            status: net_report.overall_status,
            message: format!(
                "DNS: {}, Internet: {}, Platform: {}",
                if net_report.dns_resolution_ok {
                    "ok"
                } else {
                    "fail"
                },
                if net_report.internet_reachable {
                    "ok"
                } else {
                    "fail"
                },
                match net_report
                    .probes
                    .iter()
                    .find(|probe| probe.endpoint_label == "platform")
                {
                    Some(probe) if probe.reachable => "ok",
                    Some(_) => "fail",
                    None => "not_configured",
                },
            ),
            latency_ms: net_report.avg_latency_ms,
            checked_at: net_report.checked_at,
        });

        if net_report.overall_status == HealthStatus::Unhealthy {
            report.overall_status = HealthStatus::Unhealthy;
        } else if net_report.overall_status == HealthStatus::Degraded
            && report.overall_status == HealthStatus::Healthy
        {
            report.overall_status = HealthStatus::Degraded;
        }

        report
    }

    pub fn run_doctor(&self, agin: &str, version: &str) -> DoctorReport {
        let health = self.run_health_checks(agin);
        let mut issues = Vec::new();
        let mut recommendations = Vec::new();

        let identity_ok = health
            .checks
            .iter()
            .find(|c| c.name == "identity")
            .map(|c| c.status == HealthStatus::Healthy)
            .unwrap_or(false);
        let config_ok = health
            .checks
            .iter()
            .find(|c| c.name == "config")
            .map(|c| c.status == HealthStatus::Healthy)
            .unwrap_or(false);
        let runtime_ok = health
            .checks
            .iter()
            .find(|c| c.name == "process")
            .map(|c| c.status == HealthStatus::Healthy)
            .unwrap_or(false);

        if !identity_ok {
            issues.push("Identity file missing or corrupted".to_string());
            recommendations.push("Run 'agentx setup' to reinitialize identity".to_string());
        }
        if !config_ok {
            issues.push("Config file missing or corrupted".to_string());
            recommendations.push("Run 'agentx config' to reinitialize configuration".to_string());
        }
        if !runtime_ok {
            issues.push("Agent process not running".to_string());
            recommendations.push("Run 'agentx start' to start the agent".to_string());
        }

        let storage_ok = self
            .state_store
            .exists(std::path::Path::new("storage"));
        if !storage_ok {
            issues.push("Storage directory missing".to_string());
            recommendations.push("Run 'agentx setup' to create storage directory".to_string());
        }

        let net_checker = NetworkHealthChecker::new();
        let net_report = net_checker.run_checks_sync();
        let network_ok = net_report.dns_resolution_ok && net_report.internet_reachable;

        if !network_ok {
            issues.push("Network connectivity issues detected".to_string());
            if !net_report.dns_resolution_ok {
                recommendations.push("Check DNS configuration and connectivity".to_string());
            }
            if !net_report.internet_reachable {
                recommendations.push("Check internet connectivity and proxy settings".to_string());
            }
        }
        for rec in &net_report.recommendations {
            recommendations.push(rec.clone());
        }

        let (registration_ok, registration_issue) = self.registration_gate();
        let (credential_security_ok, credential_security_issue) = self.credential_security_gate();
        let (system_integration_ok, system_issue) = self.system_integration_gate();
        let (upgrade_rollback_evidence_ok, upgrade_issue) = self.upgrade_rollback_gate();
        let (package_manifest_ok, package_issue) = self.package_manifest_gate();
        let (commercial_release_manifest_ok, commercial_release_issue) =
            self.commercial_release_manifest_gate();
        let (runtime_heartbeat_ok, runtime_heartbeat_issue) = self.runtime_heartbeat_gate();
        let (safety_decision_ok, safety_decision_issue) = self.safety_decision_gate();

        let mut blockers = Vec::new();
        if !identity_ok {
            blockers.push(DoctorBlocker {
                gate: DoctorGate::Identity,
                message: "AGIN identity is not ready for customer handoff".to_string(),
                remediation:
                    "Run setup/install and verify identity.json contains AGIN and instance_id"
                        .to_string(),
            });
        }
        if !config_ok {
            blockers.push(DoctorBlocker {
                gate: DoctorGate::Config,
                message: "Runtime configuration is missing".to_string(),
                remediation:
                    "Run agentx setup/config and preserve agent.config.json in the delivery image"
                        .to_string(),
            });
        }
        if !storage_ok {
            blockers.push(DoctorBlocker {
                gate: DoctorGate::Storage,
                message: "Storage directory is missing".to_string(),
                remediation: "Create storage under AGENTX_HOME with runtime-user write permissions"
                    .to_string(),
            });
        }
        if !network_ok {
            blockers.push(DoctorBlocker {
                gate: DoctorGate::Network,
                message: "Network checks are not customer-ready".to_string(),
                remediation: "Validate DNS, proxy, firewall, and platform health endpoint reachability in the target environment".to_string(),
            });
        }
        if !runtime_ok {
            blockers.push(DoctorBlocker {
                gate: DoctorGate::Runtime,
                message: "Runtime shell is not proving a running process".to_string(),
                remediation: "Start AGENT X and verify pidfile, heartbeat, and daemon evidence on the target host".to_string(),
            });
        }
        if !registration_ok {
            blockers.push(DoctorBlocker {
                gate: DoctorGate::Registration,
                message: registration_issue
                    .unwrap_or_else(|| "Registration/binding evidence is missing or rejected".to_string()),
                remediation: "Run agentx register/connect against the target control plane and retain valid registration, receipt, credential, and binding evidence".to_string(),
            });
        }
        if !credential_security_ok {
            blockers.push(DoctorBlocker {
                gate: DoctorGate::CredentialSecurity,
                message: credential_security_issue.unwrap_or_else(|| {
                    "Credential security evidence is missing or unsafe".to_string()
                }),
                remediation: "Persist platform/session credentials only through the encrypted credential vault, remove legacy plaintext credential files, and keep token references path-free".to_string(),
            });
        }
        if !system_integration_ok {
            blockers.push(DoctorBlocker {
                gate: DoctorGate::SystemIntegration,
                message: system_issue.unwrap_or_else(|| {
                    "System integration has no installed-service or autostart evidence".to_string()
                }),
                remediation: "Run system integration on a real target OS; permissions or service managers may block this in CI".to_string(),
            });
        }
        if !upgrade_rollback_evidence_ok {
            blockers.push(DoctorBlocker {
                gate: DoctorGate::UpgradeRollbackEvidence,
                message: upgrade_issue.unwrap_or_else(|| {
                    "Successful upgrade and rollback acceptance evidence is missing".to_string()
                }),
                remediation: "Retain successful UpgradeCompleted and RollbackCompleted evidence; plans, failures, and runtime startup evidence are not sufficient".to_string(),
            });
        }
        if !package_manifest_ok {
            blockers.push(DoctorBlocker {
                gate: DoctorGate::PackageManifest,
                message: package_issue.unwrap_or_else(|| {
                    "Package manifest/checksum evidence is missing or unverifiable".to_string()
                }),
                remediation: "Run agentx package and verify local artifact files, sizes, sha256 checksums, and manifest signatures before release".to_string(),
            });
        }
        if !runtime_heartbeat_ok {
            blockers.push(DoctorBlocker {
                gate: DoctorGate::RuntimeHeartbeat,
                message: runtime_heartbeat_issue.unwrap_or_else(|| {
                    "Runtime heartbeat evidence is missing or unverifiable".to_string()
                }),
                remediation: "Retain runtime heartbeat evidence produced by the daemon or persist runtime status evidence before acceptance".to_string(),
            });
        }
        if !safety_decision_ok {
            blockers.push(DoctorBlocker {
                gate: DoctorGate::SafetyDecision,
                message: safety_decision_issue.unwrap_or_else(|| {
                    "Safety decision evidence is missing or unverifiable".to_string()
                }),
                remediation: "Persist an evaluated SafetyDecision evidence record for guarded/high-risk runtime actions before acceptance".to_string(),
            });
        }

        for blocker in &blockers {
            if !issues.contains(&blocker.message) {
                issues.push(blocker.message.clone());
            }
            if !recommendations.contains(&blocker.remediation) {
                recommendations.push(blocker.remediation.clone());
            }
        }

        let pre_sale_ready = blockers.is_empty() && commercial_release_manifest_ok;
        if !commercial_release_manifest_ok {
            let message = commercial_release_issue.unwrap_or_else(|| {
                "Commercial all-platform release manifest is missing or not distribution-ready"
                    .to_string()
            });
            if !recommendations.contains(&message) {
                recommendations.push(message);
            }
        }
        let overall_status = if !identity_ok || !config_ok || !runtime_ok || !network_ok {
            HealthStatus::Unhealthy
        } else if !blockers.is_empty() || health.overall_status == HealthStatus::Degraded {
            HealthStatus::Degraded
        } else {
            HealthStatus::Healthy
        };

        DoctorReport {
            agin: agin.to_string(),
            version: version.to_string(),
            overall_status,
            identity_ok,
            config_ok,
            storage_ok,
            network_ok,
            runtime_ok,
            registration_ok,
            credential_security_ok,
            system_integration_ok,
            upgrade_rollback_evidence_ok,
            package_manifest_ok,
            runtime_heartbeat_ok,
            safety_decision_ok,
            pre_sale_ready,
            blockers,
            issues,
            recommendations,
            checked_at: Utc::now(),
        }
    }

    /// 构造 GateContext + ProductManifestVerifier，供 soul gate 函数使用。
    fn make_gate_context<'a>(
        &'a self,
        verifier: &'a ProductManifestVerifier,
    ) -> agentx_soul::gates::GateContext<'a> {
        agentx_soul::gates::GateContext {
            state: self.state_store.as_ref(),
            verifier,
        }
    }

    fn registration_gate(&self) -> (bool, Option<String>) {
        let verifier = ProductManifestVerifier::new(self.state_store.clone());
        let ctx = self.make_gate_context(&verifier);
        agentx_soul::gates::registration_gate(&ctx)
    }

    fn credential_security_gate(&self) -> (bool, Option<String>) {
        let verifier = ProductManifestVerifier::new(self.state_store.clone());
        let ctx = self.make_gate_context(&verifier);
        agentx_soul::gates::credential_security_gate(&ctx)
    }

    fn system_integration_gate(&self) -> (bool, Option<String>) {
        let verifier = ProductManifestVerifier::new(self.state_store.clone());
        let ctx = self.make_gate_context(&verifier);
        agentx_soul::gates::system_integration_gate(&ctx)
    }

    fn upgrade_rollback_gate(&self) -> (bool, Option<String>) {
        let verifier = ProductManifestVerifier::new(self.state_store.clone());
        let ctx = self.make_gate_context(&verifier);
        agentx_soul::gates::upgrade_rollback_gate(&ctx)
    }

    pub fn package_manifest_status(&self) -> (bool, Option<String>) {
        self.package_manifest_gate()
    }

    fn runtime_heartbeat_gate(&self) -> (bool, Option<String>) {
        let verifier = ProductManifestVerifier::new(self.state_store.clone());
        let ctx = self.make_gate_context(&verifier);
        agentx_soul::gates::runtime_heartbeat_gate(&ctx)
    }

    fn safety_decision_gate(&self) -> (bool, Option<String>) {
        let verifier = ProductManifestVerifier::new(self.state_store.clone());
        let ctx = self.make_gate_context(&verifier);
        agentx_soul::gates::safety_decision_gate(&ctx)
    }

    fn commercial_release_manifest_gate(&self) -> (bool, Option<String>) {
        let verifier = ProductManifestVerifier::new(self.state_store.clone());
        let ctx = self.make_gate_context(&verifier);
        agentx_soul::gates::commercial_release_manifest_gate(&ctx)
    }

    fn package_manifest_gate(&self) -> (bool, Option<String>) {
        let verifier = ProductManifestVerifier::new(self.state_store.clone());
        let ctx = self.make_gate_context(&verifier);
        agentx_soul::gates::package_manifest_gate(&ctx)
    }

    fn state_rel() -> &'static std::path::Path {
        std::path::Path::new("runtime_state.json")
    }

    pub fn save_state(&self) -> Result<(), RuntimeError> {
        let state = RuntimeShellState {
            process_guard: self.process_guard.clone(),
            started_at: self.started_at,
        };
        let data = serde_json::to_string_pretty(&state)?;
        self.state_store
            .write(Self::state_rel(), data.as_bytes())
            .map_err(|e| RuntimeError::Io(std::io::Error::other(e.to_string())))
    }

    pub fn load_state(&mut self) -> Result<(), RuntimeError> {
        if let Some(data) = self.state_store.read_to_string(Self::state_rel()) {
            let state: RuntimeShellState = serde_json::from_str(&data)?;
            self.process_guard = state.process_guard;
            self.started_at = state.started_at;
        }
        Ok(())
    }
}

// upgrade_evidence_is_complete / upgrade_rollback_evidence_matches /
// plaintext_secret_json 已搬入 agentx_soul::gates。

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RuntimeShellState {
    process_guard: Option<ProcessGuard>,
    started_at: Option<DateTime<Utc>>,
}


#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;
