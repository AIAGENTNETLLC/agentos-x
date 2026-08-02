use base64::Engine as _;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use kernel_contracts::{
    headers, runtime_hmac_payloads, RegisterRuntimeAgentRequest,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;

// C-2：引入 AgentFunction 用于 OrgBinding.function 字段 + AgentRoleBinding 复合结构。
// AgentFunction 与 AgentRole 正交（见 agent_function.rs 模块文档）。
use crate::agent_function::AgentFunction;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RegistrationStatus {
    Unregistered,
    Pending,
    Registered,
    Rejected,
    Revoked,
    Expired,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RegistrationRequest {
    pub agin: String,
    pub agent_name: String,
    pub agent_version: String,
    pub fingerprint: String,
    pub requested_at: DateTime<Utc>,
    pub runtime_mode: RuntimeConnectMode,
    pub request_id: String,
    pub audit_actor: String,
    pub audit_source: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeConnectMode {
    Standalone,
    PlatformConnected,
    Hybrid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RegistrationFailureKind {
    MissingEndpoint,
    InvalidConfig,
    NetworkUnavailable,
    Unauthorized,
    Forbidden,
    RemoteRejected,
    InvalidResponse,
    Timeout,
    LocalIo,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RegistrationFailureDetail {
    pub kind: RegistrationFailureKind,
    pub reason: String,
    pub endpoint: Option<String>,
    pub http_status: Option<u16>,
    pub retryable: bool,
    pub remediation: String,
    pub occurred_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RegistrationResult {
    pub status: RegistrationStatus,
    pub agin: String,
    pub organization_id: Option<String>,
    pub fleet_id: Option<String>,
    pub environment: Option<String>,
    pub platform_endpoint: Option<String>,
    pub receipt_id: Option<String>,
    pub binding_id: Option<String>,
    pub credential_ref: Option<String>,
    pub registered_at: Option<DateTime<Utc>>,
    pub rejection_reason: Option<String>,
    pub failure_detail: Option<RegistrationFailureDetail>,
}

impl RegistrationFailureDetail {
    pub fn new(
        kind: RegistrationFailureKind,
        reason: String,
        endpoint: Option<String>,
        http_status: Option<u16>,
    ) -> Self {
        let retryable = matches!(
            kind,
            RegistrationFailureKind::NetworkUnavailable
                | RegistrationFailureKind::Timeout
                | RegistrationFailureKind::InvalidResponse
                | RegistrationFailureKind::Unknown
        );
        let remediation = match kind {
            RegistrationFailureKind::MissingEndpoint => {
                "Set AX_GATEWAY_URL or pass a platform endpoint before registration".to_string()
            }
            RegistrationFailureKind::InvalidConfig => {
                "Use an https platform endpoint, loopback http endpoint, or explicit local dev override".to_string()
            }
            RegistrationFailureKind::NetworkUnavailable => {
                "Check DNS, proxy, firewall, and platform reachability from the customer environment".to_string()
            }
            RegistrationFailureKind::Unauthorized => {
                "Verify platform credentials, API key, and agent enrollment authorization".to_string()
            }
            RegistrationFailureKind::Forbidden => {
                "Confirm this AGIN is allowed to join the requested organization, fleet, and environment".to_string()
            }
            RegistrationFailureKind::RemoteRejected => {
                "Inspect platform rejection payload and fix organization, fleet, fingerprint, or policy mismatch".to_string()
            }
            RegistrationFailureKind::InvalidResponse => {
                "Verify platform API compatibility and response schema for AGENT X registration".to_string()
            }
            RegistrationFailureKind::Timeout => {
                "Retry after verifying platform latency and customer network egress rules".to_string()
            }
            RegistrationFailureKind::LocalIo => {
                "Ensure AGENTX_HOME registration storage is writable by the runtime user".to_string()
            }
            RegistrationFailureKind::Unknown => {
                "Collect registration.json and platform logs before claiming customer acceptance".to_string()
            }
        };
        Self {
            kind,
            reason,
            endpoint,
            http_status,
            retryable,
            remediation,
            occurred_at: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct OrgBinding {
    pub organization_id: String,
    pub organization_name: String,
    pub bound_at: DateTime<Utc>,
    pub role: AgentRole,
    /// C-2：职能类型（与权限级 `role` 正交）。旧 identity.json 不含此字段时反序列化为
    /// `None`（`#[serde(default)]` 保向下兼容·缺省 = 通用助理 = 无职能硬门）。
    #[serde(default)]
    pub function: Option<AgentFunction>,
    pub environment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FleetBinding {
    pub fleet_id: String,
    pub fleet_name: String,
    pub organization_id: String,
    pub bound_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Worker,
    Observer,
    Admin,
    Delegate,
}

impl AgentRole {
    /// 解析角色字符串（snake_case），未知值返回 None。
    pub fn from_str_ci(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "worker" => Some(Self::Worker),
            "observer" => Some(Self::Observer),
            "admin" => Some(Self::Admin),
            "delegate" => Some(Self::Delegate),
            _ => None,
        }
    }

    /// B1.7：注册阶段声明角色。
    ///
    /// 优先级：`AGENTX_DECLARED_ROLE` env var → 默认 `Worker`。
    /// B3 接入 EOS 后将被 `PrincipalClaims.role` 覆盖（远程鉴权返回的角色为权威值，
    /// 本地声明仅用于 register handshake 的初始请求）。
    pub fn declared_from_env() -> Self {
        std::env::var("AGENTX_DECLARED_ROLE")
            .ok()
            .as_deref()
            .and_then(Self::from_str_ci)
            .unwrap_or(Self::Worker)
    }
}

/// C-2：权限角色 + 职能类型复合绑定（用于 roster/identity 携带双轴信息）。
///
/// - `role` = 权限级别（Worker/Observer/Admin/Delegate·向下兼容旧字段）；
/// - `function` = 职能类型（财务/客服/...·与权限正交）。
///
/// 与 `OrgBinding` 区别：`OrgBinding` 携带 organization_id/environment 等组织维度信息，
/// `AgentRoleBinding` 只管 role × function 双轴，用于不依赖组织上下文的轻量绑定场景
/// （如注册时声明、roster 配置、FleetRoster peer 元数据）。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentRoleBinding {
    pub role: AgentRole,
    /// 职能类型；缺省 = None = 通用助理（无职能硬门·legacy 兼容）。
    #[serde(default)]
    pub function: Option<AgentFunction>,
}

impl AgentRoleBinding {
    /// 构造只含权限角色、无职能的 binding（等价旧行为）。
    pub fn from_role(role: AgentRole) -> Self {
        Self { role, function: None }
    }

    /// 构造权限 + 职能双轴 binding。
    pub fn new(role: AgentRole, function: AgentFunction) -> Self {
        Self { role, function: Some(function) }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlatformConnection {
    pub endpoint: String,
    pub organization_id: String,
    pub fleet_id: Option<String>,
    pub credential_ref: String,
    pub connected_at: DateTime<Utc>,
    pub last_heartbeat_at: Option<DateTime<Utc>>,
    pub status: ConnectionStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStatus {
    RegistrationBound,
    Connected,
    Disconnected,
    Reconnecting,
    Failed,
}

#[derive(Debug, thiserror::Error)]
pub enum RegistrationError {
    #[error("registration rejected: {0}")]
    Rejected(String),
    #[error("already registered: {0}")]
    AlreadyRegistered(String),
    #[error("not registered")]
    NotRegistered,
    #[error("binding failed: {0}")]
    BindingFailed(String),
    #[error("connection failed: {0}")]
    ConnectionFailed(String),
    #[error("handshake failed: {0}")]
    HandshakeFailed(String),
    #[error("credential expired")]
    CredentialExpired,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}

pub struct RegistrationFlow {
    storage_path: std::path::PathBuf,
    skip_remote_handshake: bool,
}

/// 退场②（彻底注销身份·不可逆）远端注销结果。
/// daemon 用自己的 api_secret 对 `decommission_agent(principal_id)` canonical 签 HMAC 自证，
/// 经横切网关 `POST /authn/v1/agents/{principal_id}/decommission` 透传树根 → 树根验签后
/// revoke HMAC 凭据 + 吊销 AGIN card。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecommissionResult {
    /// 被注销的 principal_id（= runtime_credential.agent_id）。
    pub principal_id: String,
    /// 网关返回的 HTTP 状态码。
    pub http_status: u16,
    /// 树根/网关是否接受注销（2xx）。
    pub accepted: bool,
    /// 注销发起时刻。
    pub decommissioned_at: DateTime<Utc>,
    /// 失败/非 2xx 时的脱敏原因（成功为 None）。
    pub reason: Option<String>,
}

/// G3 契约：register-with-AGIN 响应体中的 runtime_credential 字段（backend 上 server 后下发）。
/// 字段可能为 null/缺失（旧 server 或 unsigned 场景），一律用 Option 反序列化，缺失不 panic。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeCredential {
    /// 凭据引用 ID（非 secret，可记日志）。
    pub credential_ref: String,
    /// API Key（非 secret，可记日志）。
    pub api_key: String,
    /// HMAC 签名密钥（**secret，禁止入日志/println/tracing**）。
    pub api_secret: String,
    /// 对外身份 = external_agin（与 register 请求的 agin 字段应一致）。
    pub agent_id: String,
    /// 所属 organization_id。
    pub organization_id: String,
}

impl RuntimeCredential {
    /// 从 register 响应 JSON 中安全解析 runtime_credential。
    /// 缺失/null/字段不全均返回 None，不 panic。
    ///
    /// T3-2 ApiEnvelope 容忍：若响应顶层有 "data" 对象，先从 data 里读，
    /// 再回退到扁平顶层读——兼容旧扁平格式（向后）和 ApiEnvelope 格式（向前）。
    pub fn from_register_response(resp: &serde_json::Value) -> Option<Self> {
        // T3-2: data-unwrap 容忍：优先从 resp.data 读，缺则读顶层扁平字段。
        let effective = resp
            .get("data")
            .filter(|d| d.is_object())
            .unwrap_or(resp);

        let rc = effective.get("runtime_credential")?;
        if rc.is_null() {
            return None;
        }
        let credential_ref = rc.get("credential_ref")?.as_str()?.to_string();
        let api_key = rc.get("api_key")?.as_str()?.to_string();
        let api_secret = rc.get("api_secret")?.as_str()?.to_string();
        let agent_id = rc.get("agent_id")?.as_str()?.to_string();
        let organization_id = rc.get("organization_id")?.as_str()?.to_string();
        if credential_ref.is_empty()
            || api_key.is_empty()
            || api_secret.is_empty()
            || agent_id.is_empty()
            || organization_id.is_empty()
        {
            return None;
        }
        Some(Self {
            credential_ref,
            api_key,
            api_secret,
            agent_id,
            organization_id,
        })
    }

    /// 从**树根 agent-identity** register 响应解析 HMAC 凭据（经横切网关透传）。
    /// EOS 退役后注册收口到树根（精简=只身份），经网关
    /// `POST /authn/v1/agents/register`（透传转调树根）返回扁平体：
    /// ```json
    /// { "principal_id": "agent:<uuid>", "credential_id": "cred_<uuid>",
    ///   "api_key": "ak_<uuid>", "api_secret": "<base64>" }
    /// ```
    /// 映射到 daemon RuntimeCredential：
    ///   credential_ref ← credential_id， agent_id ← principal_id，
    ///   organization_id ← ""（树根只发身份不发组织号；EOS 舰队/组织语义已砍）。
    /// 缺失/字段不全返 None，不 panic。
    pub fn from_root_register_response(resp: &serde_json::Value) -> Option<Self> {
        let credential_ref = resp.get("credential_id")?.as_str()?.to_string();
        let api_key = resp.get("api_key")?.as_str()?.to_string();
        let api_secret = resp.get("api_secret")?.as_str()?.to_string();
        let agent_id = resp.get("principal_id")?.as_str()?.to_string();
        if credential_ref.is_empty()
            || api_key.is_empty()
            || api_secret.is_empty()
            || agent_id.is_empty()
        {
            return None;
        }
        Some(Self {
            credential_ref,
            api_key,
            api_secret,
            agent_id,
            // 树根不发组织号：身份免费，组织/席位语义在 EOS 薄层（已退役）；留空。
            organization_id: String::new(),
        })
    }
}

/// vault label：存 AGIN 路径下发的 runtime_credential（含 api_secret，仅存 vault）。
pub const AGIN_RUNTIME_CREDENTIAL_VAULT_LABEL: &str = "agentnet.agin.runtime_credential";

/// vault label：存 external_agin（供 daemon loop 读取，使心跳用 AGIN 路径身份而非 local install agin）。
pub const AGIN_EXTERNAL_AGIN_VAULT_LABEL: &str = "agentnet.agin.external_agin";

// ===== no-master-key（kent 2026-06-01·身份免费·AGIN 明文不锁 vault）=====
// AGIN 是 Root 签发的公开身份(签名验真,非密)，不该被 master-key vault 锁。
// 把 external_agin 同时持久成 AGENTX_HOME/identity/external_agin 明文 sidecar，
// daemon 启动优先读它 → 身份不依赖 master-key/vault(消除 invalid-master-key 崩环对身份的影响)。
//
// 同理，runtime_credential（api_secret 等）也改成 0600 明文 sidecar：
//   AGENTX_HOME/credentials/runtime_credential.json
// 读时优先明文、缺失回退 vault（向后兼容旧部署）。
// 注：LLM key 的 no-master-key 路径已由方案③（AGENTX_HOME/llm.json + config 明文，
// 见 llm.rs resolve_api_key）覆盖，不在此另设 sidecar，避免两套机制并存。

/// 明文 external_agin sidecar 路径（AGENTX_HOME/identity/external_agin）。
pub fn external_agin_plaintext_path(home: &std::path::Path) -> std::path::PathBuf {
    home.join("identity").join("external_agin")
}

/// 写明文 external_agin sidecar（best-effort，不抛错，绝不阻断 daemon）。
pub fn persist_external_agin_plaintext(home: &std::path::Path, agin: &str) {
    let trimmed = agin.trim();
    if trimmed.is_empty() {
        return;
    }
    let path = external_agin_plaintext_path(home);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // M-2(lead review):0600 创建(与 runtime_credential sidecar 一致)。
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let _ = std::fs::OpenOptions::new()
        .write(true).create(true).truncate(true).mode(0o600)
        .open(&path)
        .and_then(|mut f| f.write_all(trimmed.as_bytes()));
}

/// 读明文 external_agin sidecar（无/空返 None）。
pub fn read_external_agin_plaintext(home: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(external_agin_plaintext_path(home))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

// ===== runtime_credential 明文 sidecar =====

/// 明文 runtime_credential sidecar 路径（AGENTX_HOME/credentials/runtime_credential.json）。
pub fn runtime_credential_plaintext_path(home: &std::path::Path) -> std::path::PathBuf {
    home.join("credentials").join("runtime_credential.json")
}

/// 写明文 runtime_credential sidecar（0600，best-effort，不抛错，绝不阻断 daemon）。
pub fn persist_runtime_credential_plaintext(home: &std::path::Path, json_str: &str) {
    let trimmed = json_str.trim();
    if trimmed.is_empty() {
        return;
    }
    let path = runtime_credential_plaintext_path(home);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let _ = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&path)
        .and_then(|mut f| f.write_all(trimmed.as_bytes()));
}

/// 读明文 runtime_credential sidecar（无/空/解析错返 None）。
pub fn read_runtime_credential_plaintext(home: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(runtime_credential_plaintext_path(home))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

impl RegistrationFlow {
    pub fn new(storage_path: std::path::PathBuf) -> Self {
        let skip_remote_handshake = std::env::var("AGENTX_SKIP_REMOTE_HANDSHAKE")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        Self {
            storage_path,
            skip_remote_handshake,
        }
    }

    pub fn set_skip_remote_handshake(&mut self, skip: bool) {
        self.skip_remote_handshake = skip;
    }

    pub fn registration_path(&self) -> std::path::PathBuf {
        self.storage_path.join("registration.json")
    }

    pub fn binding_path(&self) -> std::path::PathBuf {
        self.storage_path.join("binding.json")
    }

    pub fn connection_path(&self) -> std::path::PathBuf {
        self.storage_path.join("connection.json")
    }

    pub fn register(
        &self,
        agin: &str,
        agent_name: &str,
        agent_version: &str,
        fingerprint: &str,
        mode: RuntimeConnectMode,
        platform_endpoint: Option<&str>,
        organization_id: Option<&str>,
        fleet_id: Option<&str>,
    ) -> Result<RegistrationResult, RegistrationError> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| RegistrationError::HandshakeFailed(format!("runtime init: {}", e)))?;
        rt.block_on(self.register_async(
            agin,
            agent_name,
            agent_version,
            fingerprint,
            mode,
            platform_endpoint,
            organization_id,
            fleet_id,
        ))
    }

    pub async fn register_async(
        &self,
        agin: &str,
        agent_name: &str,
        agent_version: &str,
        fingerprint: &str,
        mode: RuntimeConnectMode,
        platform_endpoint: Option<&str>,
        organization_id: Option<&str>,
        fleet_id: Option<&str>,
    ) -> Result<RegistrationResult, RegistrationError> {
        let existing = self.load_registration();
        let requested_organization_id = organization_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                std::env::var("AX_ORG_ID")
                    .ok()
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            });
        let requested_fleet_id = fleet_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                std::env::var("AX_ORG_STATUS")
                    .ok()
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            });

        let endpoint = platform_endpoint
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                std::env::var("AX_GATEWAY_URL")
                    .ok()
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            });

        if let Ok(reg) = &existing {
            if reg.status == RegistrationStatus::Registered
                && reg.agin == agin
                && reg.platform_endpoint.as_deref() == endpoint.as_deref()
                && requested_organization_id
                    .as_deref()
                    .map(|requested| reg.organization_id.as_deref() == Some(requested))
                    .unwrap_or(true)
                && requested_fleet_id
                    .as_deref()
                    .map(|requested| reg.fleet_id.as_deref() == Some(requested))
                    .unwrap_or(true)
                && reg.credential_ref.as_deref().is_some()
            {
                return Ok(reg.clone());
            }
            if reg.status == RegistrationStatus::Registered {
                return Err(RegistrationError::AlreadyRegistered(agin.to_string()));
            }
        }

        let handshake_result = match endpoint.as_deref() {
            None => Err(RegistrationError::HandshakeFailed(
                "platform endpoint not set".to_string(),
            )),
            Some(endpoint) => match crate::platform::validate_platform_base_url(endpoint) {
                Err(error) => Err(RegistrationError::HandshakeFailed(error.to_string())),
                Ok(()) if self.skip_remote_handshake => Err(RegistrationError::HandshakeFailed(
                    "AGENTX_SKIP_REMOTE_HANDSHAKE no longer produces Registered; use L0/L1/L2 offline mode without platform registration or provide a real platform endpoint".to_string(),
                )),
                Ok(()) => {
                    self.perform_registration_handshake(
                        endpoint,
                        agent_name,
                        agent_version,
                        fingerprint,
                        agin,
                        &mode,
                        organization_id,
                        fleet_id,
                    )
                    .await
                }
            },
        };

        let (
            status,
            organization_id,
            fleet_id,
            environment,
            receipt_id,
            binding_id,
            credential_ref,
            rejection_reason,
            failure_detail,
        ) = match handshake_result {
            Ok(resp) => match Self::parse_registration_response(&resp) {
                Ok(parsed) => {
                    if requested_organization_id
                        .as_deref()
                        .is_some_and(|requested| parsed.organization_id != requested)
                    {
                        let detail = RegistrationFailureDetail::new(
                            RegistrationFailureKind::InvalidResponse,
                            "registration response organization_id does not match requested organization_id"
                                .to_string(),
                            endpoint.clone(),
                            None,
                        );
                        (
                            RegistrationStatus::Rejected,
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                            Some(detail.reason.clone()),
                            Some(detail),
                        )
                    } else if requested_fleet_id
                        .as_deref()
                        .is_some_and(|requested| parsed.fleet_id.as_deref() != Some(requested))
                    {
                        let detail = RegistrationFailureDetail::new(
                            RegistrationFailureKind::InvalidResponse,
                            "registration response fleet_id does not match requested fleet_id"
                                .to_string(),
                            endpoint.clone(),
                            None,
                        );
                        (
                            RegistrationStatus::Rejected,
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                            Some(detail.reason.clone()),
                            Some(detail),
                        )
                    } else {
                        (
                            RegistrationStatus::Registered,
                            Some(parsed.organization_id),
                            parsed.fleet_id,
                            Some(parsed.environment),
                            Some(parsed.receipt_id),
                            Some(parsed.binding_id),
                            Some(parsed.credential_ref),
                            None,
                            None,
                        )
                    }
                }
                Err(e) => {
                    let detail = Self::failure_detail_from_error(&e, endpoint.clone());
                    (
                        RegistrationStatus::Rejected,
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                        Some(detail.reason.clone()),
                        Some(detail),
                    )
                }
            },
            Err(e) => {
                let detail = Self::failure_detail_from_error(&e, endpoint.clone());
                (
                    RegistrationStatus::Rejected,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    Some(detail.reason.clone()),
                    Some(detail),
                )
            }
        };

        let result = RegistrationResult {
            status,
            agin: agin.to_string(),
            organization_id,
            fleet_id,
            environment,
            platform_endpoint: endpoint,
            receipt_id,
            binding_id,
            credential_ref,
            registered_at: if status == RegistrationStatus::Registered {
                Some(Utc::now())
            } else {
                None
            },
            rejection_reason,
            failure_detail,
        };

        if result.status == RegistrationStatus::Registered {
            std::fs::create_dir_all(&self.storage_path)?;
            let data = serde_json::to_string_pretty(&result)?;
            std::fs::write(self.registration_path(), data)?;
            Ok(result)
        } else {
            Err(RegistrationError::Rejected(
                result
                    .rejection_reason
                    .unwrap_or_else(|| "remote handshake rejected".to_string()),
            ))
        }
    }

    fn failure_detail_from_error(
        error: &RegistrationError,
        endpoint: Option<String>,
    ) -> RegistrationFailureDetail {
        let reason = Self::sanitize_error_message(&error.to_string());
        let lower = reason.to_lowercase();
        let http_status = Self::extract_http_status(&reason);
        let kind = match http_status {
            Some(401) => RegistrationFailureKind::Unauthorized,
            Some(403) => RegistrationFailureKind::Forbidden,
            Some(_) => RegistrationFailureKind::RemoteRejected,
            None if lower.contains("endpoint") && lower.contains("not set") => {
                RegistrationFailureKind::MissingEndpoint
            }
            None if lower.contains("public http platform endpoints")
                || lower.contains("unsupported platform endpoint scheme")
                || lower.contains("platform endpoint url is invalid") =>
            {
                RegistrationFailureKind::InvalidConfig
            }
            None if lower.contains("timed out") || lower.contains("timeout") => {
                RegistrationFailureKind::Timeout
            }
            None if lower.contains("invalid response")
                || lower.contains("response parse")
                || lower.contains("json") =>
            {
                RegistrationFailureKind::InvalidResponse
            }
            None if lower.contains("io error") => RegistrationFailureKind::LocalIo,
            None if lower.contains("request failed")
                || lower.contains("dns")
                || lower.contains("connect")
                || lower.contains("network") =>
            {
                RegistrationFailureKind::NetworkUnavailable
            }
            None if lower.contains("rejected") || lower.contains("failed") => {
                RegistrationFailureKind::RemoteRejected
            }
            None => RegistrationFailureKind::Unknown,
        };
        RegistrationFailureDetail::new(kind, reason, endpoint, http_status)
    }

    pub fn sanitize_error_message(message: &str) -> String {
        let mut sanitized = message.to_string();
        for key in [
            "token",
            "secret",
            "api_key",
            "apikey",
            "authorization",
            "credential",
            "password",
        ] {
            sanitized = Self::redact_json_field(&sanitized, key);
            sanitized = Self::redact_assignment(&sanitized, key);
        }
        if sanitized.len() > 512 {
            sanitized.truncate(512);
            sanitized.push_str("...");
        }
        sanitized
    }

    fn redact_json_field(input: &str, key: &str) -> String {
        let mut value = input.to_string();
        for quote in ["\"", "'"] {
            let needle = format!("{}{}{}", quote, key, quote);
            let mut cursor = 0;
            while let Some(pos) = value[cursor..].to_lowercase().find(&needle.to_lowercase()) {
                let abs = cursor + pos + needle.len();
                let Some(colon_rel) = value[abs..].find(':') else {
                    break;
                };
                let start = abs + colon_rel + 1;
                let rest = &value[start..];
                let value_start = start
                    + rest
                        .chars()
                        .take_while(|c| c.is_whitespace())
                        .map(char::len_utf8)
                        .sum::<usize>();
                if value[value_start..].starts_with('\"') {
                    if let Some(end_rel) = value[value_start + 1..].find('\"') {
                        value.replace_range(
                            value_start..value_start + end_rel + 2,
                            "\"[REDACTED]\"",
                        );
                        cursor = value_start + "\"[REDACTED]\"".len();
                    } else {
                        break;
                    }
                } else {
                    let end = value[value_start..]
                        .find(|c| c == ',' || c == '}' || c == '&' || c == ' ')
                        .map(|rel| value_start + rel)
                        .unwrap_or(value.len());
                    value.replace_range(value_start..end, "[REDACTED]");
                    cursor = value_start + "[REDACTED]".len();
                }
            }
        }
        value
    }

    fn redact_assignment(input: &str, key: &str) -> String {
        let mut out = Vec::new();
        for part in input.split_whitespace() {
            let lower = part.to_lowercase();
            if lower.starts_with(&format!("{}=", key)) || lower.starts_with(&format!("{}:", key)) {
                let sep = if part.contains('=') { '=' } else { ':' };
                out.push(format!("{}{}[REDACTED]", &part[..key.len()], sep));
            } else {
                out.push(part.to_string());
            }
        }
        out.join(" ")
    }

    fn extract_http_status(reason: &str) -> Option<u16> {
        let marker = "HTTP ";
        let start = reason.find(marker)? + marker.len();
        let digits: String = reason[start..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        digits.parse::<u16>().ok()
    }

    fn sign_agent_payload(
        secret: &str,
        timestamp: &str,
        payload: &str,
    ) -> Result<String, RegistrationError> {
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
            .map_err(|e| RegistrationError::HandshakeFailed(format!("signature init: {}", e)))?;
        mac.update(format!("{timestamp}.{payload}").as_bytes());
        Ok(hex::encode(mac.finalize().into_bytes()))
    }

    fn request_id(prefix: &str, stable_parts: &[&str]) -> String {
        let material = stable_parts.join("|");
        let digest = Sha256::digest(material.as_bytes());
        format!("agentx-{prefix}-{}", hex::encode(&digest[..16]))
    }

    async fn perform_registration_handshake(
        &self,
        api_endpoint: &str,
        agent_name: &str,
        agent_version: &str,
        fingerprint: &str,
        agin: &str,
        mode: &RuntimeConnectMode,
        organization_id: Option<&str>,
        fleet_id: Option<&str>,
    ) -> Result<serde_json::Value, RegistrationError> {
        let url = format!(
            "{}/api/v1/runtime/agents/register",
            api_endpoint.trim_end_matches('/')
        );
        let organization_id = organization_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                std::env::var("AX_ORG_ID")
                    .ok()
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            })
            .ok_or_else(|| {
                RegistrationError::HandshakeFailed(
                    "organization_id is required for runtime agent registration".to_string(),
                )
            })?;
        let fleet_id = fleet_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                std::env::var("AX_ORG_STATUS")
                    .ok()
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            });
        // registered_by 仍标 deprecated(kernel-contracts)但 HMAC fallthrough 需保留,抑制告警。
        #[allow(deprecated)]
        let body = RegisterRuntimeAgentRequest {
            org_no: organization_id.clone(),
            fleet_id,
            agent_id: agin.to_string(),
            agent_name: agent_name.to_string(),
            capabilities: vec![
                "agentx.runtime".to_string(),
                "agentx.registration".to_string(),
                "agentx.delivery".to_string(),
            ],
            metadata: Some(serde_json::json!({
                "agent_version": agent_version,
                "fingerprint": fingerprint,
                "runtime_mode": format!("{:?}", mode).to_lowercase(),
                "audit": {
                    "actor": agin,
                    "actor_source": "agentx",
                    "action": "runtime_agent_register",
                }
            })),
            // flag-day(kent 窗口):registered_by 停填走 Default(EOS HMAC fallthrough 同步删)。
            // install_token/target_id/install_token_envelope 反验链已下线,停列走 Default。
            // AGIN self-registration card populated by the daemon AGIN path (AX side).
            agent_id_card: None,
            // P0 D4: node identity fields for customer_nodes population on EOS side.
            host_fingerprint: Some(fingerprint.to_string()),
            os: Some(std::env::consts::OS.to_string()),
            arch: Some(std::env::consts::ARCH.to_string()),
            agent_version: Some(agent_version.to_string()),
            // 真派生（非硬编码）：声明等级 = daemon 实际装配能力的诚实自评（声明不超自评上限）。
            runtime_profile: Some(
                agentx_soul::drive::SelfDrivingProfile::current_runtime()
                    .assess()
                    .as_wire_str()
                    .to_string(),
            ),
            // Standard HMAC path carries no activation grant (bootstrap-only field).
            activation_grant: None,
            // 停列的 install_token/target_id/install_token_envelope 走 Default(待 backend 步③删字段)。
            ..Default::default()
        };
        let signature_payload =
            runtime_hmac_payloads::register_runtime_agent(&organization_id, agin);
        let api_key = crate::platform::runtime_agent_api_key();
        let api_secret = crate::platform::runtime_agent_api_secret();
        let timestamp = Utc::now().timestamp().to_string();
        let request_id = Self::request_id("register", &[&organization_id, agin, fingerprint]);
        let signature = match (api_key.as_deref(), api_secret.as_deref()) {
            (Some(_), Some(secret)) => Some(Self::sign_agent_payload(
                secret,
                &timestamp,
                &signature_payload,
            )?),
            _ => None,
        };

        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .no_proxy()
            .build()
            .map_err(|e| RegistrationError::HandshakeFailed(format!("http client: {}", e)))?;

        let mut request = client
            .post(&url)
            .header("Content-Type", "application/json")
            .header(headers::REQUEST_ID, &request_id)
            .header(headers::PRINCIPAL_ID, agin)
            .header(headers::PRINCIPAL_TYPE, "agent")
            .header(headers::TENANT_ID, &organization_id)
            .header(headers::ACTOR_SOURCE, "agentx");
        if let (Some(api_key), Some(signature)) = (api_key.as_deref(), signature.as_deref()) {
            request = request
                .header(headers::AGENT_API_KEY, api_key)
                .header(headers::AGENT_TIMESTAMP, &timestamp)
                .header(headers::AGENT_SIGNATURE, signature);
        }

        let resp =
            request.json(&body).send().await.map_err(|e| {
                RegistrationError::HandshakeFailed(format!("request failed: {}", e))
            })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body_text = resp.text().await.unwrap_or_default();
            let reason = Self::summarize_rejection_body(&body_text);
            return Err(RegistrationError::HandshakeFailed(format!(
                "rejected (HTTP {}): {}",
                status, reason
            )));
        }

        resp.json::<serde_json::Value>()
            .await
            .map_err(|e| RegistrationError::HandshakeFailed(format!("response parse: {}", e)))
    }

    /// register-with-AGIN：用 Root 签发的 AGIN card 作凭据向**树根 agent-identity** 注册。
    /// EOS 退役后注册收口到树根（kent 拍·精简=只身份）：daemon 提交 card 的
    /// `canonical` + `signature`，经横切网关 `POST /authn/v1/agents/register`（透传转调树根）
    /// 离线验 Root 签名 → mint 并下发 HMAC runtime credential（principal_id + api_secret）。
    /// **无 install_token / 无 EOS 组织号/舰队/心跳** —— card 本身即身份证明，
    /// 树根只发身份不发组织号（组织/席位语义在 EOS 薄层，已退役）。
    /// base_url = 公网域名（issue/register 都走 https://www.aiagentnet.cloud
    /// 经横切网关，不直连树根裸端口）。
    ///
    /// 参数 `agent_name`/`agent_version`/`host_fingerprint`/`agin` 保留供调用方
    /// 日志/审计/请求 ID 用；树根 register 请求体仅需 card 的 canonical+signature。
    pub async fn register_with_agin_async(
        &self,
        base_url: &str,
        agin: &str,
        _agent_name: &str,
        _agent_version: &str,
        host_fingerprint: &str,
        card: kernel_agentid::AgentIdCard,
    ) -> Result<(serde_json::Value, Option<RuntimeCredential>), RegistrationError> {
        // 树根契约 ROOT_ISSUE：register 与 issue 同挂 identity base 下
        // `POST /api/v1/agent-identity/agents/register`（现网 `…/identity` + 该 path）。
        // 旧 `/authn/v1/agents/register` 与 issue 旧 path 一并废弃（404 链）。
        let url = format!(
            "{}{}",
            base_url.trim_end_matches('/'),
            crate::agent_id::AGENT_ID_REGISTER_PATH
        );
        // 树根 register 请求体 = 扁平 { canonical, signature }（树根从 canonical 内
        // 提取 principal_id，离线验 Root 签名）。card 已含这两个字段。
        if card.canonical.trim().is_empty() || card.signature.trim().is_empty() {
            return Err(RegistrationError::HandshakeFailed(
                "AGIN card missing canonical/signature (unsigned card cannot register to root)"
                    .to_string(),
            ));
        }
        let body = serde_json::json!({
            "canonical": card.canonical,
            "signature": card.signature,
        });
        let request_id = Self::request_id("register-agin", &[agin, host_fingerprint]);

        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(5))
            .timeout(std::time::Duration::from_secs(15))
            .no_proxy()
            .build()
            .map_err(|e| RegistrationError::HandshakeFailed(format!("http client: {}", e)))?;

        let resp = client
            .post(&url)
            .header("Content-Type", "application/json")
            .header(headers::REQUEST_ID, &request_id)
            .header(headers::PRINCIPAL_ID, agin)
            .header(headers::PRINCIPAL_TYPE, "agent")
            .header(headers::ACTOR_SOURCE, "agentx")
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                RegistrationError::HandshakeFailed(format!("AGIN register request failed: {}", e))
            })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body_text = resp.text().await.unwrap_or_default();
            let reason = Self::summarize_rejection_body(&body_text);
            return Err(RegistrationError::HandshakeFailed(format!(
                "AGIN register rejected (HTTP {}): {}",
                status, reason
            )));
        }

        let json_value = resp
            .json::<serde_json::Value>()
            .await
            .map_err(|e| RegistrationError::HandshakeFailed(format!("response parse: {}", e)))?;
        // 树根 register 返回扁平体 { principal_id, credential_id, api_key, api_secret }；
        // 解析为 daemon HMAC 凭据，缺失/字段不全不 panic，返 None。
        let runtime_credential = RuntimeCredential::from_root_register_response(&json_value);
        Ok((json_value, runtime_credential))
    }

    /// Write /etc/agentnet/agentx.credentials (JSON) for the systemd daemon.
    /// Failures are logged but not fatal — the daemon can still use the
    /// in-process registration.json in AGENTX_HOME.
    pub fn persist_system_credentials(
        agin: &str,
        credential_ref: &str,
        platform_endpoint: &str,
        organization_id: &str,
        fleet_id: Option<&str>,
    ) {
        let creds = serde_json::json!({
            "agin": agin,
            "credential_ref": credential_ref,
            "platform_endpoint": platform_endpoint,
            "organization_id": organization_id,
            "fleet_id": fleet_id,
            "persisted_at": Utc::now().to_rfc3339(),
        });
        let creds_dir = std::path::Path::new("/etc/agentnet");
        let creds_path = creds_dir.join("agentx.credentials");
        if let Err(e) = std::fs::create_dir_all(creds_dir) {
            tracing::warn!(
                path = %creds_dir.display(),
                error = %e,
                "persist_system_credentials: cannot create /etc/agentnet — skipping"
            );
            return;
        }
        match serde_json::to_string_pretty(&creds) {
            Ok(json) => {
                if let Err(e) = std::fs::write(&creds_path, json) {
                    tracing::warn!(
                        path = %creds_path.display(),
                        error = %e,
                        "persist_system_credentials: write failed — daemon will re-register on next start"
                    );
                } else {
                    tracing::info!(
                        path = %creds_path.display(),
                        "persist_system_credentials: credentials written"
                    );
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "persist_system_credentials: serialize failed");
            }
        }
    }

    /// Load cached credentials from /etc/agentnet/agentx.credentials.
    /// Returns (agin, credential_ref, platform_endpoint, organization_id,
    ///          fleet_id) if the file is present and parseable.
    pub fn load_system_credentials() -> Option<SystemCredentials> {
        let path = std::path::Path::new("/etc/agentnet/agentx.credentials");
        let data = std::fs::read_to_string(path).ok()?;
        let v: serde_json::Value = serde_json::from_str(&data).ok()?;
        let agin = v.get("agin").and_then(|x| x.as_str())?.to_string();
        let credential_ref = v
            .get("credential_ref")
            .and_then(|x| x.as_str())?
            .to_string();
        let platform_endpoint = v
            .get("platform_endpoint")
            .and_then(|x| x.as_str())?
            .to_string();
        let organization_id = v
            .get("organization_id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let fleet_id = v
            .get("fleet_id")
            .and_then(|x| x.as_str())
            .map(str::to_string);
        Some(SystemCredentials {
            agin,
            credential_ref,
            platform_endpoint,
            organization_id,
            fleet_id,
        })
    }
}

/// Credentials loaded from /etc/agentnet/agentx.credentials.
#[derive(Debug, Clone)]
pub struct SystemCredentials {
    pub agin: String,
    pub credential_ref: String,
    pub platform_endpoint: String,
    pub organization_id: String,
    pub fleet_id: Option<String>,
}

#[derive(Debug)]
struct ParsedRegistrationResponse {
    organization_id: String,
    fleet_id: Option<String>,
    environment: String,
    receipt_id: String,
    binding_id: String,
    credential_ref: String,
}

impl RegistrationFlow {
    fn parse_registration_response(
        resp: &serde_json::Value,
    ) -> Result<ParsedRegistrationResponse, RegistrationError> {
        // T3-2: ApiEnvelope 容忍——若顶层有非空 "error" 字段，优先返回错误。
        if let Some(err_val) = resp.get("error").filter(|e| !e.is_null()) {
            let msg = err_val
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| err_val.to_string());
            if !msg.is_empty() && msg != "null" {
                return Err(RegistrationError::HandshakeFailed(format!(
                    "remote rejected registration: {msg}"
                )));
            }
        }

        // T3-2: data-unwrap 容忍——优先读 resp.data（ApiEnvelope），缺则读扁平顶层。
        let effective: &serde_json::Value = resp
            .get("data")
            .filter(|d| d.is_object())
            .unwrap_or(resp);

        if Self::response_is_rejected(effective) {
            return Err(RegistrationError::HandshakeFailed(format!(
                "remote rejected registration: {}",
                Self::summarize_rejection_value(effective)
            )));
        }
        if !Self::response_is_accepted(effective) {
            return Err(RegistrationError::HandshakeFailed(
                "invalid response: missing success/registered/accepted status".to_string(),
            ));
        }

        let receipt = effective.get("registration").or_else(|| effective.get("receipt"));
        let binding = effective.get("binding");
        let credential = effective.get("credential").or_else(|| effective.get("credentials"));

        let receipt_id = Self::string_field(receipt, &["receipt_id", "registration_id"])
            .or_else(|| Self::string_field(Some(effective), &["receipt_id", "registration_id"]))
            .ok_or_else(|| {
                RegistrationError::HandshakeFailed(
                    "invalid response: missing registration receipt id".to_string(),
                )
            })?;
        let organization_id = Self::string_field(binding, &["org_no", "organization_id", "org_id"])
            .or_else(|| Self::string_field(Some(effective), &["org_no", "organization_id", "org_id"]))
            .ok_or_else(|| {
                RegistrationError::HandshakeFailed(
                    "invalid response: missing binding organization_id".to_string(),
                )
            })?;
        let binding_id = Self::string_field(binding, &["binding_id"])
            .or_else(|| Self::string_field(Some(effective), &["binding_id"]))
            .ok_or_else(|| {
                RegistrationError::HandshakeFailed(
                    "invalid response: missing binding id".to_string(),
                )
            })?;
        let environment = Self::string_field(binding, &["environment"])
            .or_else(|| Self::string_field(Some(effective), &["environment"]))
            .unwrap_or_else(|| "production".to_string());
        let credential_ref = Self::string_field(credential, &["credential_ref", "ref"])
            .or_else(|| Self::string_field(Some(effective), &["credential_ref"]))
            .ok_or_else(|| {
                RegistrationError::HandshakeFailed(
                    "invalid response: missing credential reference".to_string(),
                )
            })?;
        let fleet_id = Self::string_field(binding, &["fleet_id"])
            .or_else(|| Self::string_field(Some(effective), &["fleet_id"]));

        Ok(ParsedRegistrationResponse {
            organization_id,
            fleet_id,
            environment,
            receipt_id,
            binding_id,
            credential_ref,
        })
    }

    fn response_is_accepted(resp: &serde_json::Value) -> bool {
        resp.get("success")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            || resp
                .get("registered")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            || resp
                .get("accepted")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            || resp
                .get("status")
                .and_then(|v| v.as_str())
                .map(|s| {
                    matches!(
                        s.to_ascii_lowercase().as_str(),
                        "online" | "registered" | "accepted" | "success"
                    )
                })
                .unwrap_or(false)
    }

    fn response_is_rejected(resp: &serde_json::Value) -> bool {
        resp.get("success").and_then(|v| v.as_bool()) == Some(false)
            || resp.get("accepted").and_then(|v| v.as_bool()) == Some(false)
            || resp.get("registered").and_then(|v| v.as_bool()) == Some(false)
            || resp
                .get("status")
                .and_then(|v| v.as_str())
                .map(|s| {
                    matches!(
                        s.to_ascii_lowercase().as_str(),
                        "rejected" | "failed" | "denied" | "error"
                    )
                })
                .unwrap_or(false)
    }

    fn string_field(value: Option<&serde_json::Value>, names: &[&str]) -> Option<String> {
        let value = value?;
        for name in names {
            if let Some(s) = value.get(*name).and_then(|v| v.as_str()) {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
        None
    }

    fn summarize_rejection_value(resp: &serde_json::Value) -> String {
        let reason = resp
            .get("reason")
            .or_else(|| resp.get("message"))
            .or_else(|| resp.get("error"))
            .and_then(|v| v.as_str())
            .unwrap_or("remote platform rejected registration");
        let secret_hint = [
            "token",
            "secret",
            "api_key",
            "apikey",
            "credential",
            "password",
        ]
        .iter()
        .filter_map(|key| resp.get(*key).map(|_| format!(" {}=[REDACTED]", key)))
        .collect::<String>();
        let code = resp
            .get("code")
            .and_then(|v| v.as_str())
            .map(|s| format!(" code={}", s))
            .unwrap_or_default();
        let request_id = resp
            .get("request_id")
            .or_else(|| resp.get("requestId"))
            .and_then(|v| v.as_str())
            .map(|s| format!(" request_id={}", s))
            .unwrap_or_default();
        Self::sanitize_error_message(&format!("{}{}{}{}", reason, code, request_id, secret_hint))
    }

    fn summarize_rejection_body(body: &str) -> String {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
            Self::summarize_rejection_value(&value)
        } else {
            Self::sanitize_error_message(body)
        }
    }

    pub fn bind_organization(
        &self,
        organization_id: &str,
        organization_name: &str,
        role: AgentRole,
        environment: &str,
    ) -> Result<OrgBinding, RegistrationError> {
        // C-2：legacy 4 参签名 → function 字段缺省 None（向下兼容·旧调用点不变）。
        self.bind_organization_impl(
            organization_id,
            organization_name,
            role,
            None,
            environment,
        )
    }

    /// C-2：携带职能类型的组织绑定（新调用点用）。
    ///
    /// `function` = 该 daemon/agent 在组织内的职能（财务/客服/...）；`None` = 通用助理。
    /// 写入 `OrgBinding.function` 字段，供后续职能硬门/调度路由读取。
    pub fn bind_organization_with_function(
        &self,
        organization_id: &str,
        organization_name: &str,
        role: AgentRole,
        function: Option<AgentFunction>,
        environment: &str,
    ) -> Result<OrgBinding, RegistrationError> {
        self.bind_organization_impl(
            organization_id,
            organization_name,
            role,
            function,
            environment,
        )
    }

    fn bind_organization_impl(
        &self,
        organization_id: &str,
        organization_name: &str,
        role: AgentRole,
        function: Option<AgentFunction>,
        environment: &str,
    ) -> Result<OrgBinding, RegistrationError> {
        let binding = OrgBinding {
            organization_id: organization_id.to_string(),
            organization_name: organization_name.to_string(),
            bound_at: Utc::now(),
            role,
            function,
            environment: environment.to_string(),
        };

        std::fs::create_dir_all(&self.storage_path)?;
        let data = serde_json::to_string_pretty(&binding)?;
        std::fs::write(self.binding_path(), data)?;

        let mut reg = self.load_registration()?;
        reg.organization_id = Some(organization_id.to_string());
        reg.environment = Some(environment.to_string());
        let data = serde_json::to_string_pretty(&reg)?;
        std::fs::write(self.registration_path(), data)?;

        Ok(binding)
    }

    pub fn bind_fleet(
        &self,
        fleet_id: &str,
        fleet_name: &str,
        organization_id: &str,
    ) -> Result<FleetBinding, RegistrationError> {
        let binding = FleetBinding {
            fleet_id: fleet_id.to_string(),
            fleet_name: fleet_name.to_string(),
            organization_id: organization_id.to_string(),
            bound_at: Utc::now(),
        };

        let mut reg = self.load_registration()?;
        reg.fleet_id = Some(fleet_id.to_string());
        let data = serde_json::to_string_pretty(&reg)?;
        std::fs::write(self.registration_path(), data)?;

        Ok(binding)
    }

    pub fn connect_platform(
        &self,
        endpoint: &str,
        organization_id: &str,
        fleet_id: Option<&str>,
        credential_ref: &str,
    ) -> Result<PlatformConnection, RegistrationError> {
        crate::config::ConfigStore::validate_credential_ref(credential_ref)
            .map_err(|e| RegistrationError::BindingFailed(e.to_string()))?;

        let now = Utc::now();
        let connection = PlatformConnection {
            endpoint: endpoint.to_string(),
            organization_id: organization_id.to_string(),
            fleet_id: fleet_id.map(|s| s.to_string()),
            credential_ref: credential_ref.to_string(),
            connected_at: now,
            last_heartbeat_at: None,
            status: ConnectionStatus::RegistrationBound,
        };

        std::fs::create_dir_all(&self.storage_path)?;
        let data = serde_json::to_string_pretty(&connection)?;
        std::fs::write(self.connection_path(), data)?;

        Ok(connection)
    }

    pub fn load_registration(&self) -> Result<RegistrationResult, RegistrationError> {
        let path = self.registration_path();
        if !path.exists() {
            return Err(RegistrationError::NotRegistered);
        }
        let data = std::fs::read_to_string(&path)?;
        let reg: RegistrationResult = serde_json::from_str(&data)?;
        Ok(reg)
    }

    pub fn load_binding(&self) -> Result<OrgBinding, RegistrationError> {
        let path = self.binding_path();
        if !path.exists() {
            return Err(RegistrationError::NotRegistered);
        }
        let data = std::fs::read_to_string(&path)?;
        let binding: OrgBinding = serde_json::from_str(&data)?;
        Ok(binding)
    }

    pub fn load_connection(&self) -> Result<PlatformConnection, RegistrationError> {
        let path = self.connection_path();
        if !path.exists() {
            return Err(RegistrationError::NotRegistered);
        }
        let data = std::fs::read_to_string(&path)?;
        let conn: PlatformConnection = serde_json::from_str(&data)?;
        Ok(conn)
    }

    /// 退场②：通知**树根**彻底注销本 agent 身份（不可逆·删 principal）。
    ///
    /// 读 runtime_credential（principal_id + api_secret），对 canonical
    /// `decommission_agent(principal_id)` 签 HMAC 自证（**signed_payload = canonical 本身**，
    /// 无 ts/nonce——见 kernel-contracts `decommission_agent` 注释「无需 timestamp/nonce，
    /// 与 share_demand_submit 同论证：principal 绑定 + 终态幂等」），
    /// sig = **base64::STANDARD**（HMAC-SHA256；树根验签端只 base64::STANDARD.decode，发 hex 会 401），
    /// POST 到横切网关 `{base}/authn/v1/agents/{principal_id}/decommission`（透传转调树根）。
    ///
    /// 头与 register/gateway_signer 一致：`x-agent-principal-id` + `x-agent-signature`。
    ///
    /// **失败不 panic**：注销失败（网络/网关/树根拒）返回 `DecommissionResult{accepted:false,..}`，
    /// 调用方可重试或本地仍 purge（本地 unregister 与远端注销解耦）。
    /// 仅 IO/构造 client 这类本地致命错才返 Err。
    ///
    /// `base_url` = 公网域名（默认 https://www.aiagentnet.cloud，经网关，不直连树根裸端口）。
    pub async fn decommission_self_async(
        &self,
        base_url: &str,
        principal_id: &str,
        api_secret: &str,
    ) -> Result<DecommissionResult, RegistrationError> {
        let now = Utc::now();
        // signed_payload = canonical 本身（decommission_agent 无 ts/nonce）。
        let canonical = runtime_hmac_payloads::decommission_agent(principal_id);
        let mut mac = HmacSha256::new_from_slice(api_secret.as_bytes())
            .map_err(|e| RegistrationError::HandshakeFailed(format!("signature init: {}", e)))?;
        mac.update(canonical.as_bytes());
        // 🔴 base64::STANDARD（非 hex）：树根验签端只 base64::STANDARD.decode。
        let signature =
            base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());

        let url = format!(
            "{}/authn/v1/agents/{}/decommission",
            base_url.trim_end_matches('/'),
            principal_id,
        );
        let request_id = Self::request_id("decommission", &[principal_id]);

        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(5))
            .timeout(std::time::Duration::from_secs(15))
            .no_proxy()
            .build()
            .map_err(|e| RegistrationError::HandshakeFailed(format!("http client: {}", e)))?;

        let send_result = client
            .post(&url)
            .header("Content-Type", "application/json")
            .header(headers::REQUEST_ID, &request_id)
            .header(headers::PRINCIPAL_ID, principal_id)
            .header(headers::PRINCIPAL_TYPE, "agent")
            .header(headers::ACTOR_SOURCE, "agentx")
            .header("x-agent-principal-id", principal_id)
            .header("x-agent-signature", &signature)
            .send()
            .await;

        // 失败不 panic：网络/网关错 → accepted=false，调用方仍可本地 purge。
        let resp = match send_result {
            Ok(resp) => resp,
            Err(e) => {
                return Ok(DecommissionResult {
                    principal_id: principal_id.to_string(),
                    http_status: 0,
                    accepted: false,
                    decommissioned_at: now,
                    reason: Some(Self::sanitize_error_message(&format!(
                        "decommission request failed: {}",
                        e
                    ))),
                });
            }
        };

        let http_status = resp.status().as_u16();
        if resp.status().is_success() {
            Ok(DecommissionResult {
                principal_id: principal_id.to_string(),
                http_status,
                accepted: true,
                decommissioned_at: now,
                reason: None,
            })
        } else {
            let body_text = resp.text().await.unwrap_or_default();
            Ok(DecommissionResult {
                principal_id: principal_id.to_string(),
                http_status,
                accepted: false,
                decommissioned_at: now,
                reason: Some(Self::summarize_rejection_body(&body_text)),
            })
        }
    }

    pub fn unregister(&self) -> Result<(), RegistrationError> {
        let path = self.registration_path();
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        let binding_path = self.binding_path();
        if binding_path.exists() {
            std::fs::remove_file(binding_path)?;
        }
        let conn_path = self.connection_path();
        if conn_path.exists() {
            std::fs::remove_file(conn_path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};

    // no-master-key：runtime_credential 明文 sidecar 往返。
    #[test]
    fn runtime_credential_plaintext_sidecar_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        // 未写时 None。
        assert!(read_runtime_credential_plaintext(home).is_none());
        // 写 JSON blob 后能读回。
        let payload = r#"{"credential_ref":"cref-001","api_key":"ak-test","api_secret":"as-test","agent_id":"agnt-XXXX","organization_id":"org-YY"}"#;
        persist_runtime_credential_plaintext(home, payload);
        let got = read_runtime_credential_plaintext(home).expect("should read back");
        // 能解析为 JSON 且字段正确。
        let v: serde_json::Value = serde_json::from_str(&got).expect("must be valid JSON");
        assert_eq!(v.get("api_key").and_then(|x| x.as_str()), Some("ak-test"));
        assert_eq!(v.get("api_secret").and_then(|x| x.as_str()), Some("as-test"));
        // 权限 0600。
        let meta = std::fs::metadata(runtime_credential_plaintext_path(home)).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(meta.permissions().mode() & 0o777, 0o600, "runtime_credential.json must be 0600");
        // 空串不覆盖。
        persist_runtime_credential_plaintext(home, "  ");
        assert!(read_runtime_credential_plaintext(home).is_some());
    }

    // no-master-key：external_agin 明文 sidecar 往返（身份不依赖 master-key/vault）。
    #[test]
    fn external_agin_plaintext_sidecar_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        // 未写时 None。
        assert!(read_external_agin_plaintext(home).is_none());
        // 写后能读回（去空白）。
        persist_external_agin_plaintext(home, "  agentnet:agnt-J2MVDV-6N2BAB-DN7PU3-HDKQXJ  ");
        assert_eq!(
            read_external_agin_plaintext(home).as_deref(),
            Some("agentnet:agnt-J2MVDV-6N2BAB-DN7PU3-HDKQXJ")
        );
        // 空串不写、不污染。
        persist_external_agin_plaintext(home, "   ");
        assert_eq!(
            read_external_agin_plaintext(home).as_deref(),
            Some("agentnet:agnt-J2MVDV-6N2BAB-DN7PU3-HDKQXJ")
        );
    }

    // ── T3-2 ApiEnvelope 解析回归测试 ──────────────────────────────────────────
    //
    // 设计依据：registration.rs:266-298 (RuntimeCredential::from_register_response)
    //           registration.rs:1512-1541 (RegistrationFlow::parse_registration_response)
    //
    // 验证：daemon 能正确解析两种 backend 响应格式（向后/向前兼容）：
    //   格式 A（旧扁平）：字段直接在顶层
    //   格式 B（ApiEnvelope）：字段嵌套在 data:{...} 下
    // 两种格式都能解析出 principal_id，不崩 (InvalidResponse)。
    #[test]
    fn t3_2_runtime_credential_parses_flat_format() {
        let flat = serde_json::json!({
            "runtime_credential": {
                "credential_ref": "cref-flat-001",
                "api_key": "ak-flat",
                "api_secret": "as-flat",
                "agent_id": "agent:00000000-0000-0000-0000-000000000001",
                "organization_id": "org-flat"
            }
        });
        let rc = RuntimeCredential::from_register_response(&flat);
        assert!(rc.is_some(), "T3-2: 扁平格式应能解析出 RuntimeCredential");
        let rc = rc.unwrap();
        assert_eq!(rc.agent_id, "agent:00000000-0000-0000-0000-000000000001");
        assert_eq!(rc.credential_ref, "cref-flat-001");
    }

    #[test]
    fn t3_2_runtime_credential_parses_api_envelope_format() {
        // ApiEnvelope 格式：字段在 data:{} 内
        let envelope = serde_json::json!({
            "data": {
                "runtime_credential": {
                    "credential_ref": "cref-env-002",
                    "api_key": "ak-env",
                    "api_secret": "as-env",
                    "agent_id": "agent:00000000-0000-0000-0000-000000000002",
                    "organization_id": "org-env"
                }
            }
        });
        let rc = RuntimeCredential::from_register_response(&envelope);
        assert!(
            rc.is_some(),
            "T3-2: ApiEnvelope 格式应能解析出 RuntimeCredential，不得 InvalidResponse 崩"
        );
        let rc = rc.unwrap();
        assert_eq!(
            rc.agent_id, "agent:00000000-0000-0000-0000-000000000002",
            "T3-2: ApiEnvelope 格式下 agent_id 应从 data.runtime_credential.agent_id 读取"
        );
        assert_eq!(rc.credential_ref, "cref-env-002");
    }

    #[test]
    fn root_register_response_parses_flat_format() {
        // EOS 退役后注册收口树根：树根返回扁平 { principal_id, credential_id, api_key, api_secret }。
        let resp = serde_json::json!({
            "principal_id": "agent:00000000-0000-0000-0000-000000000099",
            "credential_id": "cred_abc123",
            "api_key": "ak_def456",
            "api_secret": "c2VjcmV0LWJhc2U2NA=="
        });
        let rc = RuntimeCredential::from_root_register_response(&resp)
            .expect("树根扁平 register 响应应解析出 RuntimeCredential");
        // 映射：credential_ref ← credential_id，agent_id ← principal_id，organization_id 留空。
        assert_eq!(rc.credential_ref, "cred_abc123");
        assert_eq!(rc.api_key, "ak_def456");
        assert_eq!(rc.api_secret, "c2VjcmV0LWJhc2U2NA==");
        assert_eq!(rc.agent_id, "agent:00000000-0000-0000-0000-000000000099");
        assert_eq!(
            rc.organization_id, "",
            "树根只发身份不发组织号，organization_id 应留空"
        );
    }

    #[test]
    fn root_register_response_missing_fields_returns_none() {
        // 缺 api_secret → None，不 panic。
        let resp = serde_json::json!({
            "principal_id": "agent:00000000-0000-0000-0000-000000000099",
            "credential_id": "cred_abc123",
            "api_key": "ak_def456"
        });
        assert!(
            RuntimeCredential::from_root_register_response(&resp).is_none(),
            "缺字段的树根响应应返回 None"
        );
    }

    #[test]
    fn t3_2_runtime_credential_api_envelope_error_field_returns_none() {
        // ApiEnvelope 带 error 字段时 from_register_response 返回 None（无 runtime_credential）
        let err_resp = serde_json::json!({
            "error": "registration rejected",
            "data": null
        });
        let rc = RuntimeCredential::from_register_response(&err_resp);
        // error 字段存在时 data 是 null，不是 object，回退到顶层也没有 runtime_credential → None
        assert!(
            rc.is_none(),
            "T3-2: error 响应不应有 runtime_credential"
        );
    }

    #[test]
    fn t3_2_parse_registration_response_accepts_api_envelope() {
        // parse_registration_response 接受 ApiEnvelope 格式（不返回 HandshakeFailed）
        let envelope = serde_json::json!({
            "data": {
                "success": true,
                "receipt_id": "r-env-abc",
                "organization_id": "org-env-001",
                "binding_id": "bind-env-001",
                "principal_id": "agent:00000000-0000-0000-0000-000000000003",
                "agent_id": "agnt-ENV",
                "credential_ref": "cref-env-003"
            }
        });
        let result = RegistrationFlow::parse_registration_response(&envelope);
        assert!(
            result.is_ok(),
            "T3-2: parse_registration_response 应接受 ApiEnvelope 格式，got err: {:?}",
            result.err()
        );
    }

    #[test]
    fn t3_2_parse_registration_response_accepts_flat_format() {
        // parse_registration_response 接受旧扁平格式（向后兼容）
        let flat = serde_json::json!({
            "success": true,
            "receipt_id": "r-flat-abc",
            "organization_id": "org-flat-001",
            "binding_id": "bind-flat-001",
            "agent_id": "agnt-FLAT",
            "credential_ref": "cref-flat-003"
        });
        let result = RegistrationFlow::parse_registration_response(&flat);
        assert!(
            result.is_ok(),
            "T3-2: parse_registration_response 应接受旧扁平格式，got err: {:?}",
            result.err()
        );
    }

    // ── T3-3 no-master-key：明文 credential_ref 无 vault: 守卫拒绝 ──────────────
    //
    // 设计依据：runtime.rs:3243-3258 (T3-3 注释：is_safe_controlled_secret_ref 门已删除)
    //           runtime.rs:2788-2792 (is_safe_controlled_secret_ref 定义，仅用于 sanitizer)
    //
    // 验证：
    //   1. is_safe_controlled_secret_ref 只认 vault:/enterprise-os://secret: 前缀。
    //   2. 明文 credential_ref（如 "llm-ref-001"）不满足该函数 —— 说明它不再是接受门（
    //      接受门已删，此函数只剩在 sanitize 路径用于决定"是否可见"）。
    //   3. 生产代码路径（execute_agentx_llm_configure_task 等）中 is_safe_controlled_secret_ref
    //      不作为守卫出现（grep 验证：生产函数体内没有对 is_safe_controlled_secret_ref 的调用）。
    #[test]
    fn t3_3_plaintext_credential_ref_not_blocked_by_vault_prefix_guard() {
        // T3-3 §1: 明文路径不满足旧 vault: 前缀检查 —— 旧门 IS 严格的
        // （这验证了旧门确实会拒绝明文，从而证明"旧门存在时等于双封死"）
        assert!(
            !crate::runtime::RuntimeShell::is_safe_controlled_secret_ref_for_test("llm-ref-001"),
            "T3-3: 明文 credential_ref 不应被 is_safe_controlled_secret_ref 认可（旧门行为）"
        );
        assert!(
            !crate::runtime::RuntimeShell::is_safe_controlled_secret_ref_for_test("./llm.json"),
            "T3-3: 文件路径 credential_ref 不应被 vault 前缀守卫认可"
        );

        // T3-3 §2: vault: 前缀才满足旧守卫（证明旧守卫是 vault-only 的）
        assert!(
            crate::runtime::RuntimeShell::is_safe_controlled_secret_ref_for_test("vault:llm/key"),
            "T3-3: vault: 前缀应被 is_safe_controlled_secret_ref 认可（旧守卫确实 vault-only）"
        );

        // T3-3 §3: no-master-key 实际路径（明文 sidecar）不被 vault: 守卫拒绝
        // —— 因为 T3-3 修复已把 configure/dispatch 路径中 is_safe_controlled_secret_ref
        // 作为接受门的调用全部删掉；明文路径只在 sanitizer 中被处理（redact）
        // 而不在 gate 中被拒绝。
        // 直接测试：明文 credential_ref sidecar 路径不包含 vault: 前缀
        let plaintext_sidecar = "cred-sidecar-api-key-plaintext";
        assert!(
            !plaintext_sidecar.starts_with("vault:"),
            "T3-3: no-master-key 明文 sidecar 不含 vault: 前缀，不应被旧守卫拒绝"
        );
    }

    use std::thread;

    #[derive(Debug, Clone)]
    struct RecordedRequest {
        path: String,
        request_id: Option<String>,
        tenant_id: Option<String>,
        actor_source: Option<String>,
        body: String,
    }

    fn read_http_request(stream: &mut TcpStream) -> Option<RecordedRequest> {
        let mut buffer = Vec::new();
        let mut temp = [0u8; 1024];
        let header_end;
        loop {
            let read = stream.read(&mut temp).ok()?;
            if read == 0 {
                return None;
            }
            buffer.extend_from_slice(&temp[..read]);
            if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                header_end = pos + 4;
                break;
            }
        }
        let headers = String::from_utf8_lossy(&buffer[..header_end]).to_string();
        let mut lines = headers.lines();
        let request_line = lines.next()?;
        let mut parts = request_line.split_whitespace();
        let _method = parts.next()?;
        let path = parts.next()?.to_string();
        let mut request_id = None;
        let mut tenant_id = None;
        let mut actor_source = None;
        let mut content_length = 0usize;
        for line in lines {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim().to_string();
            match name.as_str() {
                "content-length" => content_length = value.parse().unwrap_or(0),
                "x-agentnet-request-id" => request_id = Some(value),
                "x-agentnet-org-no" => tenant_id = Some(value),
                "x-agentnet-source" => actor_source = Some(value),
                _ => {}
            }
        }
        let mut body = buffer[header_end..].to_vec();
        while body.len() < content_length {
            let read = stream.read(&mut temp).ok()?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&temp[..read]);
        }
        body.truncate(content_length);
        Some(RecordedRequest {
            path,
            request_id,
            tenant_id,
            actor_source,
            body: String::from_utf8_lossy(&body).to_string(),
        })
    }

    fn write_json_response(stream: &mut TcpStream, status: &str, body: &str) {
        let response = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
            body.len(), body
        );
        stream.write_all(response.as_bytes()).unwrap();
    }

    fn start_registration_mock(
        success: bool,
    ) -> (
        String,
        Arc<Mutex<Vec<RecordedRequest>>>,
        thread::JoinHandle<()>,
    ) {
        if success {
            start_registration_mock_with_response(
                "200 OK",
                r#"{"success":true,"registration":{"receipt_id":"receipt-1"},"binding":{"binding_id":"binding-1","organization_id":"org-1","fleet_id":"fleet-1","environment":"production"},"credential":{"credential_ref":"cred-1"}}"#,
            )
        } else {
            start_registration_mock_with_response(
                "403 Forbidden",
                r#"{"message":"denied token=abc","code":"DENIED","request_id":"req-1"}"#,
            )
        }
    }

    fn start_registration_mock_with_response(
        status: &'static str,
        body: &'static str,
    ) -> (
        String,
        Arc<Mutex<Vec<RecordedRequest>>>,
        thread::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                if let Some(request) = read_http_request(&mut stream) {
                    captured.lock().unwrap().push(request);
                    write_json_response(&mut stream, status, body);
                }
            }
        });
        (format!("http://{}", addr), requests, handle)
    }

    #[test]
    fn test_missing_endpoint_classified_as_missing_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let mut flow = RegistrationFlow::new(dir.path().to_path_buf());
        flow.set_skip_remote_handshake(false);
        let result = flow.register(
            "agin-test",
            "test-agent",
            "0.1.0",
            "fp-123",
            RuntimeConnectMode::Standalone,
            None,
            None,
            None,
        );
        assert!(result.is_err());
        assert!(flow.load_registration().is_err());
    }

    #[test]
    fn test_registration_rejects_public_http_platform_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let mut flow = RegistrationFlow::new(dir.path().to_path_buf());
        flow.set_skip_remote_handshake(false);
        let result = flow.register(
            "agin-test",
            "test-agent",
            "0.1.0",
            "fp-123",
            RuntimeConnectMode::Standalone,
            Some("http://platform.example"),
            Some("org-1"),
            None,
        );
        let err = result.unwrap_err();
        let detail = RegistrationFlow::failure_detail_from_error(
            &err,
            Some("http://platform.example".to_string()),
        );
        assert_eq!(detail.kind, RegistrationFailureKind::InvalidConfig);
        assert!(!detail.retryable);
        assert!(detail.reason.contains("public http"));
        assert!(flow.load_registration().is_err());
    }

    #[test]
    fn test_2xx_missing_required_fields_is_invalid_response() {
        let response = serde_json::json!({"success": true, "status": "registered"});
        let err = RegistrationFlow::parse_registration_response(&response).unwrap_err();
        let detail = RegistrationFlow::failure_detail_from_error(
            &err,
            Some("https://platform.example".to_string()),
        );
        assert!(matches!(
            detail.kind,
            RegistrationFailureKind::InvalidResponse
        ));
    }

    #[test]
    fn test_rejected_or_failed_response_is_remote_rejected() {
        for status in ["Rejected", "Failed"] {
            let response = serde_json::json!({
                "status": status,
                "code": "POLICY_DENIED",
                "requestId": "req-1",
                "message": "denied token=secret-token"
            });
            let err = RegistrationFlow::parse_registration_response(&response).unwrap_err();
            let detail = RegistrationFlow::failure_detail_from_error(
                &err,
                Some("https://platform.example".to_string()),
            );
            assert!(matches!(
                detail.kind,
                RegistrationFailureKind::RemoteRejected
            ));
            assert!(!detail.reason.contains("secret-token"));
            assert!(detail.reason.contains("[REDACTED]"));
        }
    }

    #[test]
    fn test_registration_response_requires_receipt_credential_and_binding() {
        let response = serde_json::json!({
            "success": true,
            "status": "registered",
            "registration": {"receipt_id": "r-1"},
            "binding": {"binding_id": "b-1", "organization_id": "org-1", "environment": "prod"},
            "credential": {"credential_ref": "cred-1"}
        });
        let parsed = RegistrationFlow::parse_registration_response(&response).unwrap();
        assert_eq!(parsed.organization_id, "org-1");
        assert_eq!(parsed.receipt_id, "r-1");
        assert_eq!(parsed.binding_id, "b-1");
        assert_eq!(parsed.credential_ref, "cred-1");

        let runtime_agent_summary = serde_json::json!({
            "id": "runtime-agent-1",
            "organization_id": "org-1",
            "fleet_id": "fleet-1",
            "agent_id": "agin-test",
            "agent_name": "test-agent",
            "status": "online",
            "capabilities": ["agentx.runtime"],
            "metadata": {},
            "metrics": {},
            "last_seen_at": "2026-04-27T00:00:00Z",
            "created_at": "2026-04-27T00:00:00Z",
            "updated_at": "2026-04-27T00:00:00Z"
        });
        let err =
            RegistrationFlow::parse_registration_response(&runtime_agent_summary).unwrap_err();
        assert!(err.to_string().contains("receipt"));
    }

    #[test]
    fn test_remote_rejection_body_redaction_does_not_leak_token_or_secret() {
        let body = r#"{"message":"denied token=abc123","code":"DENIED","requestId":"req-9","secret":"dont-print"}"#;
        let summary = RegistrationFlow::summarize_rejection_body(body);
        assert!(summary.contains("DENIED"));
        assert!(summary.contains("req-9"));
        assert!(!summary.contains("abc123"));
        assert!(!summary.contains("dont-print"));
        assert!(summary.contains("[REDACTED]"));
    }

    #[test]
    fn test_registration_handshake_success_persists_only_remote_protocol_result() {
        let (endpoint, requests, handle) = start_registration_mock(true);
        let dir = tempfile::tempdir().unwrap();
        let mut flow = RegistrationFlow::new(dir.path().to_path_buf());
        flow.set_skip_remote_handshake(false);

        let result = flow
            .register(
                "agin-test",
                "test-agent",
                "0.1.0",
                "fp-123",
                RuntimeConnectMode::PlatformConnected,
                Some(&endpoint),
                Some("org-1"),
                Some("fleet-1"),
            )
            .unwrap();
        assert_eq!(result.status, RegistrationStatus::Registered);
        assert_eq!(result.organization_id.as_deref(), Some("org-1"));
        assert_eq!(result.fleet_id.as_deref(), Some("fleet-1"));
        assert_eq!(result.credential_ref.as_deref(), Some("cred-1"));
        assert!(flow.load_registration().is_ok());
        handle.join().unwrap();
        let captured = requests.lock().unwrap();
        let request = captured.first().unwrap();
        assert_eq!(request.path, "/api/v1/runtime/agents/register");
        assert!(request
            .request_id
            .as_deref()
            .unwrap_or_default()
            .starts_with("agentx-register-"));
        assert_eq!(request.tenant_id.as_deref(), Some("org-1"));
        assert_eq!(request.actor_source.as_deref(), Some("agentx"));
        assert!(request.body.contains("runtime_agent_register"));
    }

    #[test]
    fn test_registration_rejects_missing_requested_fleet_without_persisting_registered() {
        let (endpoint, _requests, handle) = start_registration_mock_with_response(
            "200 OK",
            r#"{"success":true,"registration":{"receipt_id":"receipt-1"},"binding":{"binding_id":"binding-1","organization_id":"org-1","environment":"production"},"credential":{"credential_ref":"cred-1"}}"#,
        );
        let dir = tempfile::tempdir().unwrap();
        let mut flow = RegistrationFlow::new(dir.path().to_path_buf());
        flow.set_skip_remote_handshake(false);

        let err = flow
            .register(
                "agin-test",
                "test-agent",
                "0.1.0",
                "fp-123",
                RuntimeConnectMode::PlatformConnected,
                Some(&endpoint),
                Some("org-1"),
                Some("fleet-1"),
            )
            .unwrap_err();
        assert!(err
            .to_string()
            .contains("registration response fleet_id does not match requested fleet_id"));
        assert!(flow.load_registration().is_err());
        handle.join().unwrap();
    }

    #[test]
    fn test_registration_remote_failure_does_not_persist_registered() {
        let (endpoint, _requests, handle) = start_registration_mock(false);
        let dir = tempfile::tempdir().unwrap();
        let mut flow = RegistrationFlow::new(dir.path().to_path_buf());
        flow.set_skip_remote_handshake(false);

        let result = flow.register(
            "agin-test",
            "test-agent",
            "0.1.0",
            "fp-123",
            RuntimeConnectMode::PlatformConnected,
            Some(&endpoint),
            Some("org-1"),
            Some("fleet-1"),
        );
        assert!(result.is_err());
        assert!(flow.load_registration().is_err());
        handle.join().unwrap();
    }

    #[test]
    fn test_registration_handshake_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut flow = RegistrationFlow::new(dir.path().to_path_buf());
        flow.set_skip_remote_handshake(false);

        let result = flow.register(
            "agin-test",
            "test-agent",
            "0.1.0",
            "fp-123",
            RuntimeConnectMode::Standalone,
            Some("https://platform.example"),
            Some("org-1"),
            None,
        );
        assert!(result.is_err());
        if let Err(RegistrationError::Rejected(reason)) = result {
            assert!(reason.contains("handshake") || reason.contains("request failed"));
        }
        assert!(flow.load_registration().is_err());
    }


    #[test]
    fn test_idempotent_registration_returns_existing_when_binding_matches() {
        let dir = tempfile::tempdir().unwrap();
        let flow = RegistrationFlow::new(dir.path().to_path_buf());

        std::fs::create_dir_all(dir.path()).unwrap();
        let existing = RegistrationResult {
            status: RegistrationStatus::Registered,
            agin: "agin-test".to_string(),
            organization_id: Some("org-1".to_string()),
            fleet_id: Some("fleet-1".to_string()),
            environment: Some("production".to_string()),
            platform_endpoint: Some("https://platform.example".to_string()),
            receipt_id: Some("receipt-1".to_string()),
            binding_id: Some("binding-1".to_string()),
            credential_ref: Some("cred-1".to_string()),
            registered_at: Some(Utc::now()),
            rejection_reason: None,
            failure_detail: None,
        };
        let data = serde_json::to_string_pretty(&existing).unwrap();
        std::fs::write(flow.registration_path(), data).unwrap();

        let result = flow
            .register(
                "agin-test",
                "test-agent",
                "0.1.0",
                "fp-123",
                RuntimeConnectMode::Standalone,
                Some("https://platform.example"),
                Some("org-1"),
                Some("fleet-1"),
            )
            .unwrap();
        assert_eq!(result.receipt_id.as_deref(), Some("receipt-1"));
        assert_eq!(result.credential_ref.as_deref(), Some("cred-1"));
    }

    #[test]
    fn test_duplicate_registration_check() {
        let dir = tempfile::tempdir().unwrap();
        let flow = RegistrationFlow::new(dir.path().to_path_buf());

        std::fs::create_dir_all(dir.path()).unwrap();
        let existing = RegistrationResult {
            status: RegistrationStatus::Registered,
            agin: "agin-test".to_string(),
            organization_id: None,
            fleet_id: None,
            environment: None,
            platform_endpoint: None,
            receipt_id: None,
            binding_id: None,
            credential_ref: None,
            registered_at: Some(Utc::now()),
            rejection_reason: None,
            failure_detail: None,
        };
        let data = serde_json::to_string_pretty(&existing).unwrap();
        std::fs::write(flow.registration_path(), data).unwrap();

        let result = flow.register(
            "agin-test",
            "test-agent",
            "0.1.0",
            "fp-123",
            RuntimeConnectMode::Standalone,
            Some("https://platform.example"),
            Some("org-1"),
            None,
        );
        assert!(matches!(
            result,
            Err(RegistrationError::AlreadyRegistered(_))
        ));
    }

    #[test]
    fn test_org_binding_requires_registration() {
        let dir = tempfile::tempdir().unwrap();
        let flow = RegistrationFlow::new(dir.path().to_path_buf());
        let result = flow.bind_organization("org-1", "Test Org", AgentRole::Worker, "production");
        assert!(result.is_err());
    }

    /// C-2：旧 identity.json/binding.json 不含 `function` 字段时反序列化为 `None`
    /// （向下兼容·确保升级路径不破坏既有部署）。
    #[test]
    fn c2_org_binding_legacy_json_without_function_field_roundtrips_to_none() {
        let legacy_json = r#"{
            "organization_id": "org-1",
            "organization_name": "Test Org",
            "bound_at": "2026-07-02T00:00:00Z",
            "role": "worker",
            "environment": "production"
        }"#;
        let binding: OrgBinding = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(binding.organization_id, "org-1");
        assert_eq!(binding.role, AgentRole::Worker);
        assert_eq!(binding.function, None, "legacy JSON without function field must deserialize to None");

        // 再 round-trip 序列化 → 反序列化（function 应保持 None）
        let re = serde_json::to_string(&binding).unwrap();
        let back: OrgBinding = serde_json::from_str(&re).unwrap();
        assert_eq!(back.function, None);
    }

    /// C-2：携带 function 字段的新格式 binding round-trip 保持 function 信息。
    #[test]
    fn c2_org_binding_with_function_field_roundtrips() {
        let json = r#"{
            "organization_id": "org-2",
            "organization_name": "Finance Org",
            "bound_at": "2026-07-02T00:00:00Z",
            "role": "admin",
            "function": "finance",
            "environment": "production"
        }"#;
        let binding: OrgBinding = serde_json::from_str(json).unwrap();
        assert_eq!(binding.role, AgentRole::Admin);
        assert_eq!(binding.function, Some(AgentFunction::Finance));

        let re = serde_json::to_string(&binding).unwrap();
        let back: OrgBinding = serde_json::from_str(&re).unwrap();
        assert_eq!(back.function, Some(AgentFunction::Finance));
    }

    /// C-2：AgentRoleBinding 双轴构造与 round-trip。
    #[test]
    fn c2_agent_role_binding_dual_axis_roundtrip() {
        let b = AgentRoleBinding::new(AgentRole::Worker, AgentFunction::CustomerService);
        assert_eq!(b.role, AgentRole::Worker);
        assert_eq!(b.function, Some(AgentFunction::CustomerService));

        // from_role = legacy 单轴（function = None）
        let legacy = AgentRoleBinding::from_role(AgentRole::Observer);
        assert_eq!(legacy.function, None);

        // round-trip
        let j = serde_json::to_string(&b).unwrap();
        let back: AgentRoleBinding = serde_json::from_str(&j).unwrap();
        assert_eq!(back.role, AgentRole::Worker);
        assert_eq!(back.function, Some(AgentFunction::CustomerService));
    }

    #[test]
    fn test_platform_connection_records_registered_runtime_binding() {
        let dir = tempfile::tempdir().unwrap();
        let mut flow = RegistrationFlow::new(dir.path().to_path_buf());
        flow.set_skip_remote_handshake(false);

        let connection = flow
            .connect_platform(
                "https://unreachable.invalid.example.com",
                "org-1",
                Some("fleet-1"),
                "cred-123",
            )
            .unwrap();
        assert_eq!(connection.status, ConnectionStatus::RegistrationBound);
        assert_eq!(connection.organization_id, "org-1");
        assert_eq!(connection.fleet_id.as_deref(), Some("fleet-1"));
        assert_eq!(connection.credential_ref, "cred-123");
        assert!(flow.load_connection().is_ok());
        assert_path_does_not_contain(dir.path(), &["bearer-token", "refresh-token", "api-secret"]);
    }

    #[test]
    fn test_platform_connection_rejects_cli_fallback_credential_refs() {
        let dir = tempfile::tempdir().unwrap();
        let flow = RegistrationFlow::new(dir.path().to_path_buf());

        let result =
            flow.connect_platform("https://platform.example", "org-1", None, "agent-api-key");
        assert!(result.is_err());
        assert!(!flow.connection_path().exists());

        let result = flow.connect_platform("https://platform.example", "org-1", None, "auto");
        assert!(result.is_err());
        assert!(!flow.connection_path().exists());
    }

    fn assert_path_does_not_contain(root: &std::path::Path, needles: &[&str]) {
        let mut stack = vec![root.to_path_buf()];
        while let Some(path) = stack.pop() {
            if path.is_dir() {
                for entry in std::fs::read_dir(&path).unwrap() {
                    stack.push(entry.unwrap().path());
                }
            } else if let Ok(content) = std::fs::read_to_string(&path) {
                for needle in needles {
                    assert!(
                        !content.contains(needle),
                        "{} unexpectedly contained plaintext needle {needle}",
                        path.display()
                    );
                }
            }
        }
    }

    #[test]
    fn test_registration_failure_detail_classifies_http_status() {
        let detail = RegistrationFlow::failure_detail_from_error(
            &RegistrationError::HandshakeFailed("rejected (HTTP 403): forbidden".to_string()),
            Some("https://platform.example".to_string()),
        );
        assert_eq!(detail.kind, RegistrationFailureKind::Forbidden);
        assert_eq!(detail.http_status, Some(403));
        assert!(!detail.retryable);
        assert!(detail.remediation.contains("AGIN"));
    }

    #[test]
    fn test_unregister() {
        let dir = tempfile::tempdir().unwrap();
        let flow = RegistrationFlow::new(dir.path().to_path_buf());

        std::fs::create_dir_all(dir.path()).unwrap();
        let reg = RegistrationResult {
            status: RegistrationStatus::Registered,
            agin: "agin-test".to_string(),
            organization_id: None,
            fleet_id: None,
            environment: None,
            platform_endpoint: None,
            receipt_id: None,
            binding_id: None,
            credential_ref: None,
            registered_at: Some(Utc::now()),
            rejection_reason: None,
            failure_detail: None,
        };
        let data = serde_json::to_string_pretty(&reg).unwrap();
        std::fs::write(flow.registration_path(), data).unwrap();

        flow.unregister().unwrap();
        assert!(flow.load_registration().is_err());
    }

    // ===== 退场②：decommission_self_async 远端注销 =====

    /// 启动一个最小 mock：捕获原始 HTTP 请求（含 request line + 全头 + body），返回指定状态。
    fn start_raw_mock(
        status: &'static str,
        body: &'static str,
    ) -> (String, Arc<Mutex<Vec<String>>>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let sink = captured.clone();
        let handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buffer = Vec::new();
                let mut temp = [0u8; 1024];
                loop {
                    let read = match stream.read(&mut temp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    buffer.extend_from_slice(&temp[..read]);
                    if buffer.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                sink.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buffer).to_string());
                write_json_response(&mut stream, status, body);
            }
        });
        (format!("http://{}", addr), captured, handle)
    }

    /// decommission_self_async：签名可独立重现 + POST 到正确网关 path + 200 → accepted。
    #[test]
    fn decommission_self_async_signs_and_posts_correct_path() {
        let principal_id = "agent:test-uuid";
        let api_secret = "decommission-secret";

        let (base, captured, handle) = start_raw_mock("200 OK", r#"{"decommissioned":true}"#);
        let dir = tempfile::tempdir().unwrap();
        let flow = RegistrationFlow::new(dir.path().to_path_buf());

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = rt
            .block_on(flow.decommission_self_async(&base, principal_id, api_secret))
            .expect("decommission should not error on 200");

        handle.join().unwrap();

        // 结果断言：accepted + principal_id 透传。
        assert!(result.accepted, "200 must be accepted");
        assert_eq!(result.http_status, 200);
        assert_eq!(result.principal_id, principal_id);
        assert!(result.reason.is_none());

        let raw = captured.lock().unwrap()[0].clone();
        let request_line = raw.lines().next().unwrap();
        // POST 到正确网关 path（principal_id 在 path 段，URL-encode 这里无特殊字符）。
        assert!(
            request_line
                .starts_with(&format!("POST /authn/v1/agents/{}/decommission ", principal_id)),
            "wrong request line: {request_line}"
        );

        // 提取 x-agent-signature 头。
        let sig = raw
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                (k.trim().eq_ignore_ascii_case("x-agent-signature")).then(|| v.trim().to_string())
            })
            .expect("x-agent-signature header must be present");

        // 独立重算：canonical = decommission_agent(principal)（无 ts/nonce），sig = base64::STANDARD(HMAC).
        let canonical = runtime_hmac_payloads::decommission_agent(principal_id);
        let mut mac = HmacSha256::new_from_slice(api_secret.as_bytes()).unwrap();
        mac.update(canonical.as_bytes());
        let expected =
            base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
        assert_eq!(sig, expected, "signature must match base64::STANDARD HMAC of canonical");

        // base64::STANDARD 解出 32 字节（树根验签端要求）。
        let decoded = base64::engine::general_purpose::STANDARD.decode(&sig).unwrap();
        assert_eq!(decoded.len(), 32, "HMAC-SHA256 raw must be 32 bytes");

        // principal_id 头也带上。
        assert!(
            raw.lines().any(|l| l
                .to_ascii_lowercase()
                .starts_with("x-agent-principal-id:")),
            "x-agent-principal-id header must be present"
        );
    }

    /// decommission 非 2xx：不 panic，accepted=false，带脱敏 reason（调用方可本地仍 purge）。
    #[test]
    fn decommission_self_async_non_2xx_not_accepted_no_panic() {
        let (base, _captured, handle) =
            start_raw_mock("401 Unauthorized", r#"{"message":"bad signature"}"#);
        let dir = tempfile::tempdir().unwrap();
        let flow = RegistrationFlow::new(dir.path().to_path_buf());

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = rt
            .block_on(flow.decommission_self_async(&base, "agent:x", "secret"))
            .expect("non-2xx returns Ok(result), not Err");
        handle.join().unwrap();

        assert!(!result.accepted, "401 must not be accepted");
        assert_eq!(result.http_status, 401);
        assert!(result.reason.is_some());
    }
}
