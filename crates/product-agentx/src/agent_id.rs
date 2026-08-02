//! AGIN (AgentNet Identity) 自注册身份层 — SUB-1 (D1/D2/D3) agentx 端。
//!
//! 替换 legacy `identity.rs` 的本地 `agin-{uuid}` 生成 + install_token 反验模型，
//! 改为「部署=出生 → 首启采硬件锚 + CSPRNG runtime uuid → Root EOS RS256 签发 AGIN
//! → 离线公钥验签」。本模块只负责 agentx 端的**锚采集 + runtime uuid + 上报请求构造**
//! (AX-1/AX-2)；调 Root issue endpoint + 存 vault 在 `registration.rs` (AX-4)，
//! RS256 离线验签在 AX-5。
//!
//! 契约对齐：`地基/文档/对接契约/ROOT_ISSUE.md`
//! `POST /api/v1/agent-identity/agent-id/issue`（相对 identity base，**非**旧 `/authn/v1/…` 404 路径）。
//! 关键约束（lead 裁定 + backend 写死）：
//! - 幂等主锚 = `board_serial`（不是 runtime uuid）；uuid 只作 AGIN 双边熵，**不进幂等键**。
//!   重装后 vault 清、uuid 重生，靠 board_serial dedup 命中返回同一 AGIN，不铸孤儿证。
//! - `agent_runtime_uuid` 必须 CSPRNG 现取，**禁从指纹/board_serial 派生**（否则双边熵退化为单边）。
//! - IPv6 global absent 不阻断签发。

use base64::{engine::general_purpose::URL_SAFE_NO_PAD as BASE64_URL, Engine};
use rand::RngCore;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::process::Command;
use utoipa::ToSchema;

/// runtime 部署环境枚举（契约 `runtime_environment`，5 值）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeEnvironment {
    BareMetal,
    VmCloud,
    ContainerUnprivileged,
    ContainerPrivileged,
    Unknown,
}

impl RuntimeEnvironment {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BareMetal => "bare_metal",
            Self::VmCloud => "vm_cloud",
            Self::ContainerUnprivileged => "container_unprivileged",
            Self::ContainerPrivileged => "container_privileged",
            Self::Unknown => "unknown",
        }
    }
}

/// agent 上报的 assurance **候选**值（契约 `client_assurance_candidate`）。
/// 最终 assurance_level 由 Root EOS 裁决，agent 不可自行认定 hardware_strong。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssuranceCandidate {
    HardwareStrong,
    VmAttested,
    ContainerLow,
    UnknownLow,
}

impl AssuranceCandidate {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HardwareStrong => "hardware_strong",
            Self::VmAttested => "vm_attested",
            Self::ContainerLow => "container_low",
            Self::UnknownLow => "unknown_low",
        }
    }
}

/// 4 项硬件锚（契约 `hardware_anchors`）。
/// 容器内 / 权限不足时字段可空，由 Root 端按降级链裁决 assurance。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct HardwareAnchors {
    /// 幂等主锚：dmidecode system-serial / macOS IOPlatformSerialNumber。
    pub board_serial: String,
    /// 次锚（board 缺时降级）：Linux /etc/machine-id / macOS IOPlatformUUID。
    pub machine_id: String,
    /// 首个非虚拟网卡 MAC，容器内可空。
    pub primary_mac: String,
    /// CPU brand+core 派生，辅助不入幂等键。
    pub cpu_signature: String,
}

impl HardwareAnchors {
    /// 当前主机最佳努力采集。任一字段不可得时留空，不 panic、不阻断。
    pub fn collect() -> Self {
        Self {
            board_serial: collect_board_serial(),
            machine_id: collect_machine_id(),
            primary_mac: collect_primary_mac(),
            cpu_signature: collect_cpu_signature(),
        }
    }

    /// board_serial 缺时是否需走次锚降级（Root 端裁决用，agent 侧提示）。
    pub fn has_strong_anchor(&self) -> bool {
        !self.board_serial.trim().is_empty()
    }
}

/// agentx 首启采集的完整自注册材料（用于构造 issue 请求）。
///
/// 树根契约字段名是 `runtime_uuid`（见 ROOT_ISSUE §3.1）；本结构体内字段名保留
/// `agent_runtime_uuid` 语义，序列化时 rename 对齐。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentIdIssueRequest {
    /// CSPRNG 128bit base64url，首启现取，双边熵之一，禁从指纹派生。
    #[serde(rename = "runtime_uuid")]
    pub agent_runtime_uuid: String,
    pub hardware_anchors: HardwareAnchors,
    pub runtime_environment: RuntimeEnvironment,
    /// 仅候选，最终由 Root 裁决；树根可忽略未知字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_assurance_candidate: Option<AssuranceCandidate>,
}

impl AgentIdIssueRequest {
    /// 首启采集：现取 CSPRNG uuid + 采锚 + 探测环境 + 候选 assurance。
    pub fn collect() -> Self {
        let hardware_anchors = HardwareAnchors::collect();
        let runtime_environment = detect_runtime_environment();
        let client_assurance_candidate =
            Some(assurance_candidate(&hardware_anchors, runtime_environment));
        Self {
            agent_runtime_uuid: generate_agent_runtime_uuid(),
            hardware_anchors,
            runtime_environment,
            client_assurance_candidate,
        }
    }
}

/// AX-2：CSPRNG 生成 128-bit `agent_runtime_uuid`，base64url 无填充。
/// 必须现取，禁从硬件指纹派生 —— 它是 Root↔agent 双边熵的 agent 侧贡献。
pub fn generate_agent_runtime_uuid() -> String {
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    BASE64_URL.encode(bytes)
}

/// agent 侧 assurance 候选裁决（最终值仍由 Root 端定）。
fn assurance_candidate(anchors: &HardwareAnchors, env: RuntimeEnvironment) -> AssuranceCandidate {
    match env {
        RuntimeEnvironment::BareMetal if anchors.has_strong_anchor() => {
            AssuranceCandidate::HardwareStrong
        }
        RuntimeEnvironment::VmCloud => AssuranceCandidate::VmAttested,
        RuntimeEnvironment::ContainerUnprivileged
        | RuntimeEnvironment::ContainerPrivileged => AssuranceCandidate::ContainerLow,
        _ => AssuranceCandidate::UnknownLow,
    }
}

/// Root EOS 裁决的最终 assurance 等级（契约 resp `assurance_level`）。
/// 比 AssuranceCandidate 多一档 `unsigned_local`：A3 领证失败时 agent 降级运行用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssuranceLevel {
    HardwareStrong,
    VmAttested,
    ContainerLow,
    UnknownLow,
    /// 尚未领证（领证失败/离线），agent 以 local_id 降级运行，联网补签（A3/R2）。
    UnsignedLocal,
}

impl AssuranceLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HardwareStrong => "hardware_strong",
            Self::VmAttested => "vm_attested",
            Self::ContainerLow => "container_low",
            Self::UnknownLow => "unknown_low",
            Self::UnsignedLocal => "unsigned_local",
        }
    }
}

/// AGIN card 状态（契约 resp `card_status`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CardStatus {
    Active,
    PendingReplace,
}

impl CardStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::PendingReplace => "pending_replace",
        }
    }
}

/// Root 公钥 JWK（契约 resp `root_public_key`），首启随 issue 响应内嵌下发。
/// RSA（n/e）与 Ed25519 OKP（x/crv）均容忍；缺字段默认空串，避免 issue 成功后反序列化失败降级 unsigned_local。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RootPublicKeyJwk {
    #[serde(default)]
    pub kid: String,
    #[serde(default)]
    pub kty: String,
    #[serde(default)]
    pub alg: String,
    #[serde(rename = "use", default)]
    pub use_: String,
    /// RSA modulus（OKP 路径可空）。
    #[serde(default)]
    pub n: String,
    /// RSA exponent（OKP 路径可空）。
    #[serde(default)]
    pub e: String,
    /// Ed25519 public key (OKP)。
    #[serde(default)]
    pub x: String,
    #[serde(default)]
    pub crv: String,
}

/// `POST /authn/v1/agent-id/issue` 响应（契约 resp 全字段，WM-3d34c239）。
///
/// 终态（基石权威）：响应卡体携带签发时的 `canonical` 串 + `signature`（RS256 detached over
/// SHA256(canonical)）。验签方一律对卡携带串验签，不从 DTO 字段重建 canonical。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentIdIssueResponse {
    /// `agentnet:agnt-XXXX-XXXX-XXXX-XXXX`，base32 24char + 前缀槽位。
    pub agin: String,
    pub assurance_level: AssuranceLevel,
    /// RS256(SHA256(canonical)) base64url-no-pad，detached 分离签名。
    pub signature: String,
    pub key_id: String,
    pub issued_at: String,
    pub root_public_key: RootPublicKeyJwk,
    pub card_status: CardStatus,
    pub server_nonce_committed: bool,
    /// SHA256hex(server_nonce)（兼容旧 Root 部署；终态不用于重建 canonical，保留字段向后兼容）。
    #[serde(default)]
    pub server_nonce_hash: String,
    /// agent 身份系统分配的 principal_id (`agent:<uuid v4>`)。
    /// `#[serde(default)]` 兼容旧 Root 没回此字段的部署。
    #[serde(default)]
    pub principal_id: Option<String>,
    /// 基石签发的 canonical 串（serde_json 字母序紧凑 JSON）。
    /// 验签方直接对此串验签，不重建。`#[serde(default)]` 兼容旧签发端未带此字段的部署。
    #[serde(default)]
    pub canonical: Option<String>,
}

/// 存入 vault 的 AGIN 身份证（issue 响应 + agent 侧本地材料）。
/// 重启读 vault 命中即不重新 issue（少打一次 Root，钉点 2 落地）。
///
/// 终态（基石权威）：持久化基石签发的 `canonical` 串 + `signature`。
/// 验签通过 `to_kernel_card()` 委托 `kernel_agentid::verify_card` 对携带串验签，不重建。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct StoredAgentIdCard {
    /// external_agin：Root 签发的对外身份（公开 API 返此值，AX-7）。
    pub agin: String,
    pub assurance_level: AssuranceLevel,
    /// RS256(SHA256(canonical)) base64url-no-pad。
    pub signature: String,
    pub key_id: String,
    pub issued_at: String,
    pub root_public_key: RootPublicKeyJwk,
    pub card_status: CardStatus,
    /// 首签时现取的 CSPRNG uuid（双边熵 agent 侧贡献），重启复用、不重生。
    pub agent_runtime_uuid: String,
    /// 首启上报的 runtime_environment（辅助本地展示，不参与验签）。
    pub runtime_environment: RuntimeEnvironment,
    /// 兼容旧 vault 文件（旧 Root 部署无 canonical 字段时用于降级路径）。
    #[serde(default)]
    pub server_nonce_hash: String,
    /// agent 身份系统分配的 principal_id (`agent:<uuid v4>`)，与 agin 一对一映射。
    /// register 时上报给 control-plane。
    /// `#[serde(default)]` 兼容旧 vault 文件（升级前已存的 card 无此字段，读为 None，
    /// 下次 issue 重签时由 Root 回填）。
    #[serde(default)]
    pub principal_id: Option<String>,
    /// 基石签发的 canonical 串（验签方直接对此串验签，不重建）。
    /// `#[serde(default)]` 兼容旧 vault 文件（旧 card 无此字段，read 为 None；
    /// 此时 is_signed/verify 降级使用旧路径）。
    #[serde(default)]
    pub canonical: Option<String>,
}

impl StoredAgentIdCard {
    pub fn from_issue(
        resp: AgentIdIssueResponse,
        agent_runtime_uuid: String,
        runtime_environment: RuntimeEnvironment,
    ) -> Self {
        Self {
            agin: resp.agin,
            assurance_level: resp.assurance_level,
            signature: resp.signature,
            key_id: resp.key_id,
            issued_at: resp.issued_at,
            root_public_key: resp.root_public_key,
            card_status: resp.card_status,
            agent_runtime_uuid,
            runtime_environment,
            server_nonce_hash: resp.server_nonce_hash,
            principal_id: resp.principal_id,
            canonical: resp.canonical,
        }
    }

    /// 是否已成功领证（非 unsigned_local 降级态）。
    pub fn is_signed(&self) -> bool {
        self.assurance_level != AssuranceLevel::UnsignedLocal && !self.signature.is_empty()
    }

    /// 转 shared `kernel-agentid::AgentIdCard`（两端同一验签源 / register req 构造，防 drift）。
    ///
    /// 终态（基石权威）：直接用卡携带的 `canonical` 串，不重建。
    /// `principal_id` 从 canonical 取（issue 响应带，或 stored card 字段）。
    pub fn to_kernel_card(&self) -> kernel_agentid::AgentIdCard {
        // canonical 优先用存储的 canonical 串（基石路径）。
        let canonical = self.canonical.clone().unwrap_or_default();
        // principal_id：优先 stored card 字段，fallback 从 canonical 解析。
        let principal_id = self.principal_id.clone().unwrap_or_else(|| {
            serde_json::from_str::<serde_json::Value>(&canonical)
                .ok()
                .and_then(|v| v.get("principal_id").and_then(|p| p.as_str()).map(str::to_string))
                .unwrap_or_default()
        });
        kernel_agentid::AgentIdCard {
            agin: self.agin.clone(),
            principal_id,
            canonical,
            signature: self.signature.clone(),
            key_id: self.key_id.clone(),
            trust_tier: String::new(),
            runtime_environment: self.runtime_environment.as_str().to_string(),
            anchor_kind: String::new(),
        }
    }
}

/// 树根 AGIN 签发路径（相对 `ROOT_IDENTITY_URL` / identity base）。
/// 真源：`ROOT_ISSUE.md` · `POST /api/v1/agent-identity/agent-id/issue`。
/// 旧 `/authn/v1/agent-id/issue` 在现网 identity 前缀下 **404**，禁止回退。
pub const AGENT_ID_ISSUE_PATH: &str = "/api/v1/agent-identity/agent-id/issue";

/// 树根 register 路径（HMAC 凭据领取）。
pub const AGENT_ID_REGISTER_PATH: &str = "/api/v1/agent-identity/agents/register";

/// AX-4 首启自注册结果。**领证失败不返回 Err** —— A3「领证失败不阻断出生」。
#[derive(Debug, Clone)]
pub enum SelfRegisterOutcome {
    /// 领证成功，已拿到 Root RS256 签发的 AGIN card。
    Signed(StoredAgentIdCard),
    /// 领证失败（离线/网络/Root 5xx/4xx/解析失败），agent 以 unsigned_local 降级运行，
    /// 持有本次现取的 agent_runtime_uuid，联网后可凭同一锚补签（钉点1 dedup 命中返同证）。
    UnsignedLocal {
        agent_runtime_uuid: String,
        reason: String,
    },
}

impl SelfRegisterOutcome {
    pub fn is_signed(&self) -> bool {
        matches!(self, Self::Signed(_))
    }
}

/// 把 issue HTTP 响应体映射为 outcome（纯函数，便于测试）。解析失败 → 降级而非 panic。
fn map_issue_response(
    body: &str,
    agent_runtime_uuid: &str,
    runtime_environment: RuntimeEnvironment,
) -> SelfRegisterOutcome {
    match serde_json::from_str::<AgentIdIssueResponse>(body) {
        Ok(resp) => {
            // principal_id may only live inside canonical on some root builds.
            let mut card = StoredAgentIdCard::from_issue(
                resp,
                agent_runtime_uuid.to_string(),
                runtime_environment,
            );
            if card.principal_id.is_none() {
                if let Some(ref can) = card.canonical {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(can) {
                        card.principal_id = v
                            .get("principal_id")
                            .and_then(|p| p.as_str())
                            .map(str::to_string);
                    }
                }
            }
            SelfRegisterOutcome::Signed(card)
        }
        Err(e) => {
            let snippet: String = body.chars().take(240).collect();
            SelfRegisterOutcome::UnsignedLocal {
                agent_runtime_uuid: agent_runtime_uuid.to_string(),
                reason: format!("issue response parse failed: {e}; body_snippet={snippet}"),
            }
        }
    }
}

/// AX-4：首启自注册 —— 采锚 + CSPRNG uuid → POST Root `/agent-id/issue` → 解析 AGIN card。
/// 失败一律降级 `unsigned_local`（不阻断出生），由调用方决定是否存 vault / 何时补签。
///
/// 注意：本路径与 legacy install_token `bootstrap_register_async` **完全独立**（R1 Phase A
/// 加法先行，旧路径不动）；Phase C 全量迁移后才删旧路径（AX-6）。
pub async fn self_register(
    root_base_url: &str,
    request: &AgentIdIssueRequest,
) -> SelfRegisterOutcome {
    let url = format!(
        "{}{}",
        root_base_url.trim_end_matches('/'),
        AGENT_ID_ISSUE_PATH
    );
    let uuid = request.agent_runtime_uuid.clone();

    let client = match reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(3))
        .timeout(std::time::Duration::from_secs(15))
        .no_proxy()
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return SelfRegisterOutcome::UnsignedLocal {
                agent_runtime_uuid: uuid,
                reason: format!("http client build failed: {e}"),
            };
        }
    };

    match client.post(&url).json(request).send().await {
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            if status.is_success() {
                map_issue_response(&body, &uuid, request.runtime_environment)
            } else {
                SelfRegisterOutcome::UnsignedLocal {
                    agent_runtime_uuid: uuid,
                    reason: format!("issue rejected (HTTP {status})"),
                }
            }
        }
        Err(e) => SelfRegisterOutcome::UnsignedLocal {
            agent_runtime_uuid: uuid,
            reason: format!("issue request failed (offline/unreachable): {e}"),
        },
    }
}

/// AX-4：首启完整流程 —— 先查明文 card sidecar，命中已签证则复用不重 issue（钉点2，少打 Root）；
/// 未命中则采集 + 自注册 + 存明文 sidecar。返回最终持有的 outcome。
///
/// no-master-key（旧技术评审裁定 2026-06-01·真 no-master-key 1.0.0）：card 持久走
/// 0600 明文 sidecar（identity/agent_id_card.json），不依赖 vault/master_key。AGIN 是 Root
/// 签发的公开身份（签名验真、非密），不该被 master-key vault 锁。`home` = AGENTX_HOME。
pub async fn bootstrap_agent_id(home: &std::path::Path, root_base_url: &str) -> SelfRegisterOutcome {
    // 重启路径：明文 card sidecar 已有已签证 → 复用，不重新 issue。
    if let Some(existing) = load_agent_id_card_plaintext(home) {
        if existing.is_signed() {
            // 门① A：旧 card 可能在 principal_id 分配前签发（principal_id=None，旧库机器）→
            // 直接复用会导致注册永远拿不到 agent:<uuid>。principal_id 已有 → 直接复用（少打 Root）。
            if existing.principal_id.is_some() {
                return SelfRegisterOutcome::Signed(existing);
            }
            // principal_id 缺失 → 重新向 Root issue 自愈：同硬件锚(machine_id/board_serial dedup)
            // 命中 → Root 返既有 AGIN + 既有 principal_id 回填。**红线：dedup-preserving，绝不
            // mint 新 agent / 不轮换 AGIN**——re-issue 返回不同 AGIN（异常）则拒绝轮换、保守复用
            // 旧 card；re-issue 失败（网络等）也复用旧 card，不阻断 daemon（下次再自愈）。
            let request = AgentIdIssueRequest::collect();
            let outcome = self_register(root_base_url, &request).await;
            if let SelfRegisterOutcome::Signed(card) = &outcome {
                if card.agin == existing.agin {
                    store_agent_id_card_plaintext(home, card);
                    return outcome;
                }
                tracing::warn!(
                    existing_agin = %existing.agin,
                    reissued_agin = %card.agin,
                    "AGIN re-issue 返回不同 AGIN，拒绝轮换身份，复用旧 card（principal_id 仍缺，下次再自愈）"
                );
            }
            return SelfRegisterOutcome::Signed(existing);
        }
    }

    let request = AgentIdIssueRequest::collect();
    let outcome = self_register(root_base_url, &request).await;
    if let SelfRegisterOutcome::Signed(card) = &outcome {
        store_agent_id_card_plaintext(home, card);
    }
    outcome
}

// ===== no-master-key：AGIN card 明文 sidecar（旧技术评审裁定 2026-06-01·真 no-master-key 1.0.0）=====
// 完整 StoredAgentIdCard（agin/principal_id/signature/assurance）从 vault 迁 0600 明文 sidecar，
// daemon 不依赖 master-key/vault 即可复用 card（重启不重 issue）+ 门① re-issue 回填。
// AGIN 是 Root 签发的公开身份（签名验真、非密），不该被 master-key vault 锁。

/// 明文 AGIN card sidecar 路径（AGENTX_HOME/identity/agent_id_card.json）。
pub fn agent_id_card_plaintext_path(home: &std::path::Path) -> std::path::PathBuf {
    home.join("identity").join("agent_id_card.json")
}

/// 写 0600 明文 card sidecar（best-effort，不抛错，绝不阻断 daemon）。
pub fn store_agent_id_card_plaintext(home: &std::path::Path, card: &StoredAgentIdCard) {
    let Ok(blob) = serde_json::to_string(card) else {
        return;
    };
    let path = agent_id_card_plaintext_path(home);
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
        .and_then(|mut f| f.write_all(blob.as_bytes()));
}

/// 读明文 card sidecar（无/解析失败返 None，重启首启判定用）。
pub fn load_agent_id_card_plaintext(home: &std::path::Path) -> Option<StoredAgentIdCard> {
    let data = std::fs::read_to_string(agent_id_card_plaintext_path(home)).ok()?;
    serde_json::from_str(&data).ok()
}

// ───────────────────────── AX-7 双 ID（external_agin / local_id）─────────────────────────

/// 运行时内部稳定 ID（local_id）。首启即可得、**不依赖 Root 签发** —— 即使
/// unsigned_local（未领证）agent 也持有 local_id 可运行（A3 出生与领证解耦）。
/// 从 agent_runtime_uuid 确定性派生（非密、稳定；uuid 持久化则重启不变）。
pub fn local_id_from_uuid(agent_runtime_uuid: &str) -> String {
    let h = sha256_hex(agent_runtime_uuid);
    format!("local-{}", &h[..24])
}

/// 双 ID 身份视图：`external_agin`（Root 签发，对外经济身份）+ `local_id`（运行时内部）。
/// 公开 API 一律返 external_agin；runtime 内部引用走 local_id。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentIdentity {
    /// 运行时内部 ID，恒存在。
    pub local_id: String,
    /// Root RS256 签发的对外 AGIN；未领证（unsigned_local）时为 None。
    pub external_agin: Option<String>,
    pub assurance_level: AssuranceLevel,
}

impl AgentIdentity {
    /// 从首启自注册 outcome 构造双 ID 视图。
    pub fn from_outcome(outcome: &SelfRegisterOutcome) -> Self {
        match outcome {
            SelfRegisterOutcome::Signed(card) => Self {
                local_id: local_id_from_uuid(&card.agent_runtime_uuid),
                external_agin: Some(card.agin.clone()),
                assurance_level: card.assurance_level,
            },
            SelfRegisterOutcome::UnsignedLocal {
                agent_runtime_uuid,
                ..
            } => Self {
                local_id: local_id_from_uuid(agent_runtime_uuid),
                external_agin: None,
                assurance_level: AssuranceLevel::UnsignedLocal,
            },
        }
    }

    /// 从已存明文 sidecar card 构造。
    pub fn from_card(card: &StoredAgentIdCard) -> Self {
        Self {
            local_id: local_id_from_uuid(&card.agent_runtime_uuid),
            external_agin: Some(card.agin.clone()),
            assurance_level: card.assurance_level,
        }
    }

    /// 公开 API 用：对外身份。已领证返 external_agin；unsigned_local 返 None
    /// —— 公开面**不暴露 local_id 冒充 AGIN**（local_id 仅 runtime 内部用）。
    pub fn public_identifier(&self) -> Option<&str> {
        self.external_agin.as_deref()
    }

    pub fn is_signed(&self) -> bool {
        self.external_agin.is_some()
    }
}

// ───────────────────────── AX-5 RS256 离线验签 ─────────────────────────

use rsa::{BigUint, Pkcs1v15Sign, RsaPublicKey};
use sha2::{Digest, Sha256};

#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    #[error("jwk decode failed: {0}")]
    JwkDecode(String),
    #[error("signature base64url decode failed: {0}")]
    SignatureDecode(String),
    #[error("unsupported jwk: expected RSA/RS256, got kty={kty} alg={alg}")]
    UnsupportedJwk { kty: String, alg: String },
    #[error("rsa public key build failed: {0}")]
    KeyBuild(String),
    #[error("signature verification failed")]
    SignatureInvalid,
}

/// SHA-256 → 小写 hex（契约 agent_runtime_uuid_hash / server_nonce_hash 编码口径）。
pub fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    hex::encode(digest)
}

/// JWK(n/e base64url-no-pad 大端) → RsaPublicKey。
pub fn rsa_public_key_from_jwk(jwk: &RootPublicKeyJwk) -> Result<RsaPublicKey, VerifyError> {
    if jwk.kty != "RSA" || jwk.alg != "RS256" {
        return Err(VerifyError::UnsupportedJwk {
            kty: jwk.kty.clone(),
            alg: jwk.alg.clone(),
        });
    }
    let n_bytes = BASE64_URL
        .decode(jwk.n.as_bytes())
        .map_err(|e| VerifyError::JwkDecode(format!("n: {e}")))?;
    let e_bytes = BASE64_URL
        .decode(jwk.e.as_bytes())
        .map_err(|e| VerifyError::JwkDecode(format!("e: {e}")))?;
    let n = BigUint::from_bytes_be(&n_bytes);
    let e = BigUint::from_bytes_be(&e_bytes);
    RsaPublicKey::new(n, e).map_err(|e| VerifyError::KeyBuild(e.to_string()))
}

/// detached RS256（RSASSA-PKCS1-v1_5 / SHA-256）验签：验 signature 是否覆盖 message。
pub fn verify_rs256(
    pubkey: &RsaPublicKey,
    message: &[u8],
    signature_b64url: &str,
) -> Result<(), VerifyError> {
    let sig = BASE64_URL
        .decode(signature_b64url.as_bytes())
        .map_err(|e| VerifyError::SignatureDecode(e.to_string()))?;
    let hashed = Sha256::digest(message);
    pubkey
        .verify(Pkcs1v15Sign::new::<Sha256>(), &hashed, &sig)
        .map_err(|_| VerifyError::SignatureInvalid)
}

/// AX-5：离线验一张 AGIN card 的 Root 签名。完全自包含——card 内嵌 root_public_key
/// （首启随 resp 下发，钉点3）。
///
/// 信任源 = card 内嵌 root_public_key（仅适合验「自己存的证」）。
/// JWKS 必须同时带 RSA(n/e) 与 OKP Ed25519(x/crv) 字段——现网树根已 EdDSA 签卡，
/// 漏掉 `x`/`crv` 会导致 issue 成功后 `verify` 必失败、daemon 退出码 1 崩溃循环
/// （宇 2026-08-02 实锤：`AGIN self-verify failed: signature verification failed`）。
pub fn verify_agent_id_card(card: &StoredAgentIdCard) -> Result<(), VerifyError> {
    let jwk = root_public_key_to_jwk_value(&card.root_public_key);
    let jwks = serde_json::json!({ "keys": [jwk] });
    let trusted = kernel_agentid::TrustedJwks::from_jwks_json(&jwks)
        .map_err(|e| VerifyError::JwkDecode(e.to_string()))?;
    kernel_agentid::verify_card(&card.to_kernel_card(), &trusted)
        .map(|_| ())
        .map_err(|e| {
            tracing::warn!(error = %e, "AGIN card verify_card failed");
            VerifyError::SignatureInvalid
        })
}

/// Build a JWKS key object from stored root_public_key (RSA and/or Ed25519 OKP).
pub fn root_public_key_to_jwk_value(pk: &RootPublicKeyJwk) -> serde_json::Value {
    let mut key = serde_json::Map::new();
    if !pk.kid.is_empty() {
        key.insert("kid".into(), serde_json::json!(pk.kid));
    }
    if !pk.kty.is_empty() {
        key.insert("kty".into(), serde_json::json!(pk.kty));
    }
    if !pk.alg.is_empty() {
        key.insert("alg".into(), serde_json::json!(pk.alg));
    }
    if !pk.use_.is_empty() {
        key.insert("use".into(), serde_json::json!(pk.use_));
    }
    // RSA
    if !pk.n.is_empty() {
        key.insert("n".into(), serde_json::json!(pk.n));
    }
    if !pk.e.is_empty() {
        key.insert("e".into(), serde_json::json!(pk.e));
    }
    // Ed25519 OKP (tree-root current signer)
    if !pk.x.is_empty() {
        key.insert("x".into(), serde_json::json!(pk.x));
    }
    if !pk.crv.is_empty() {
        key.insert("crv".into(), serde_json::json!(pk.crv));
    } else if pk.kty.eq_ignore_ascii_case("OKP") && !pk.x.is_empty() {
        key.insert("crv".into(), serde_json::json!("Ed25519"));
    }
    serde_json::Value::Object(key)
}

// ───────────────────────── 平台探测（best-effort，不可得即空）─────────────────────────

fn run_capture(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn collect_board_serial() -> String {
    #[cfg(target_os = "macos")]
    {
        if let Some(out) = run_capture("ioreg", &["-rd1", "-c", "IOPlatformExpertDevice"]) {
            if let Some(serial) = parse_ioreg_field(&out, "IOPlatformSerialNumber") {
                return serial;
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        // dmidecode 需 root；失败留空，由 Root 端降级到 machine_id。
        if let Some(s) = run_capture("dmidecode", &["-s", "system-serial-number"]) {
            let s = s.lines().last().unwrap_or("").trim().to_string();
            if !s.is_empty() && !is_dmi_placeholder(&s) {
                return s;
            }
        }
        if let Ok(s) = std::fs::read_to_string("/sys/class/dmi/id/board_serial") {
            let s = s.trim().to_string();
            if !s.is_empty() && !is_dmi_placeholder(&s) {
                return s;
            }
        }
    }
    String::new()
}

fn collect_machine_id() -> String {
    #[cfg(target_os = "macos")]
    {
        if let Some(out) = run_capture("ioreg", &["-rd1", "-c", "IOPlatformExpertDevice"]) {
            if let Some(uuid) = parse_ioreg_field(&out, "IOPlatformUUID") {
                return uuid;
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        for path in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
            if let Ok(s) = std::fs::read_to_string(path) {
                let s = s.trim().to_string();
                if !s.is_empty() {
                    return s;
                }
            }
        }
    }
    String::new()
}

fn collect_primary_mac() -> String {
    #[cfg(target_os = "linux")]
    {
        // 取首个非 loopback / 非虚拟（lo/docker/veth/br-）网卡 MAC。
        if let Ok(entries) = std::fs::read_dir("/sys/class/net") {
            let mut names: Vec<String> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| {
                    n != "lo"
                        && !n.starts_with("docker")
                        && !n.starts_with("veth")
                        && !n.starts_with("br-")
                        && !n.starts_with("virbr")
                })
                .collect();
            names.sort();
            for name in names {
                if let Ok(mac) = std::fs::read_to_string(format!("/sys/class/net/{name}/address")) {
                    let mac = mac.trim().to_string();
                    if !mac.is_empty() && mac != "00:00:00:00:00:00" {
                        return mac;
                    }
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        // en0 通常是主网卡。
        if let Some(out) = run_capture("ifconfig", &["en0"]) {
            for line in out.lines() {
                let line = line.trim();
                if let Some(rest) = line.strip_prefix("ether ") {
                    let mac = rest.trim().to_string();
                    if !mac.is_empty() {
                        return mac;
                    }
                }
            }
        }
    }
    String::new()
}

fn collect_cpu_signature() -> String {
    #[cfg(target_os = "macos")]
    {
        if let Some(brand) = run_capture("sysctl", &["-n", "machdep.cpu.brand_string"]) {
            let cores = run_capture("sysctl", &["-n", "hw.ncpu"]).unwrap_or_default();
            return format!("{brand}|cores={cores}");
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(info) = std::fs::read_to_string("/proc/cpuinfo") {
            let brand = info
                .lines()
                .find(|l| l.starts_with("model name"))
                .and_then(|l| l.split(':').nth(1))
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let cores = info.lines().filter(|l| l.starts_with("processor")).count();
            if !brand.is_empty() {
                return format!("{brand}|cores={cores}");
            }
        }
    }
    String::new()
}

/// 容器/虚拟化探测。顺序：systemd-detect-virt → /proc/1/cgroup → /.dockerenv → dmidecode 信号。
/// IPv6 global absent **不**参与裁决、不阻断（A3/R2）。
pub fn detect_runtime_environment() -> RuntimeEnvironment {
    #[cfg(target_os = "linux")]
    {
        // 1. systemd-detect-virt --container / --vm
        if run_capture("systemd-detect-virt", &["--container", "--quiet"]).is_some()
            || std::path::Path::new("/.dockerenv").exists()
            || std::path::Path::new("/run/.containerenv").exists()
        {
            return container_privilege();
        }
        if let Some(cgroup) = std::fs::read_to_string("/proc/1/cgroup").ok() {
            if cgroup.contains("docker")
                || cgroup.contains("containerd")
                || cgroup.contains("kubepods")
                || cgroup.contains("lxc")
            {
                return container_privilege();
            }
        }
        // 2. VM 信号
        if let Some(virt) = run_capture("systemd-detect-virt", &["--vm", "--quiet"]) {
            let _ = virt;
            return RuntimeEnvironment::VmCloud;
        }
        if let Some(product) = run_capture("dmidecode", &["-s", "system-product-name"]) {
            let p = product.to_lowercase();
            if p.contains("kvm")
                || p.contains("virtual")
                || p.contains("vmware")
                || p.contains("openstack")
                || p.contains("droplet")
                || p.contains("alibaba")
                || p.contains("tencent")
            {
                return RuntimeEnvironment::VmCloud;
            }
            return RuntimeEnvironment::BareMetal;
        }
        return RuntimeEnvironment::Unknown;
    }
    #[cfg(target_os = "macos")]
    {
        // macOS 端基本为 bare metal 开发机；VM 信号取 model/vendor，不因缺 IPv6 阻断。
        if let Some(model) = run_capture("sysctl", &["-n", "hw.model"]) {
            let m = model.to_lowercase();
            if m.contains("vmware") || m.contains("virtual") || m.contains("parallels") {
                return RuntimeEnvironment::VmCloud;
            }
            return RuntimeEnvironment::BareMetal;
        }
        RuntimeEnvironment::Unknown
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        RuntimeEnvironment::Unknown
    }
}

#[cfg(target_os = "linux")]
fn container_privilege() -> RuntimeEnvironment {
    // privileged 容器通常能读到完整 /dev 或具备 CAP_SYS_ADMIN；这里用 /proc/1/status CapEff 粗判。
    if let Ok(status) = std::fs::read_to_string("/proc/1/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("CapEff:") {
                // 0x...ffffffffff 形态 = 全能力 ≈ privileged
                let hex = rest.trim().trim_start_matches("0x");
                if hex.len() >= 12 && hex.chars().all(|c| c == 'f') {
                    return RuntimeEnvironment::ContainerPrivileged;
                }
            }
        }
    }
    RuntimeEnvironment::ContainerUnprivileged
}

#[cfg(target_os = "macos")]
fn parse_ioreg_field(out: &str, field: &str) -> Option<String> {
    // 形如:  "IOPlatformSerialNumber" = "C02XXXXX"
    for line in out.lines() {
        if line.contains(field) {
            if let Some(eq) = line.split('=').nth(1) {
                let val = eq.trim().trim_matches('"').to_string();
                if !val.is_empty() {
                    return Some(val);
                }
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn is_dmi_placeholder(s: &str) -> bool {
    let l = s.to_lowercase();
    l.is_empty()
        || l.contains("to be filled")
        || l.contains("not specified")
        || l.contains("default string")
        || l == "none"
        || l == "system serial number"
        || l == "0"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_uuid_is_csprng_128bit_base64url() {
        let a = generate_agent_runtime_uuid();
        let b = generate_agent_runtime_uuid();
        // 16 bytes → base64url 无填充 = 22 字符
        assert_eq!(a.len(), 22, "expected 22-char base64url for 128-bit");
        assert!(!a.contains('='), "base64url no-pad must not contain '='");
        assert!(!a.contains('+') && !a.contains('/'), "must be url-safe alphabet");
        assert_ne!(a, b, "two CSPRNG draws must differ");
        // 可解码回 16 字节
        let decoded = BASE64_URL.decode(a.as_bytes()).expect("decodable");
        assert_eq!(decoded.len(), 16);
    }

    #[test]
    fn runtime_environment_serializes_to_contract_snake_case() {
        assert_eq!(RuntimeEnvironment::BareMetal.as_str(), "bare_metal");
        assert_eq!(
            serde_json::to_value(RuntimeEnvironment::ContainerUnprivileged).unwrap(),
            serde_json::json!("container_unprivileged")
        );
        assert_eq!(
            serde_json::from_value::<RuntimeEnvironment>(serde_json::json!("vm_cloud")).unwrap(),
            RuntimeEnvironment::VmCloud
        );
    }

    #[test]
    fn assurance_candidate_serializes_to_contract_values() {
        assert_eq!(AssuranceCandidate::HardwareStrong.as_str(), "hardware_strong");
        assert_eq!(
            serde_json::to_value(AssuranceCandidate::UnknownLow).unwrap(),
            serde_json::json!("unknown_low")
        );
    }

    #[test]
    fn issue_request_json_shape_matches_contract_keys() {
        let req = AgentIdIssueRequest {
            agent_runtime_uuid: "AAAAAAAAAAAAAAAAAAAAAA".to_string(),
            hardware_anchors: HardwareAnchors {
                board_serial: "BS123".to_string(),
                machine_id: "MID456".to_string(),
                primary_mac: "00:11:22:33:44:55".to_string(),
                cpu_signature: "Apple M3|cores=8".to_string(),
            },
            runtime_environment: RuntimeEnvironment::BareMetal,
            client_assurance_candidate: Some(AssuranceCandidate::HardwareStrong),
        };
        let v = serde_json::to_value(&req).unwrap();
        // 契约 req 顶层键（runtime_uuid 为树根字段名）
        assert!(
            v.get("runtime_uuid").is_some(),
            "ROOT_ISSUE requires runtime_uuid, got keys: {:?}",
            v.as_object().map(|o| o.keys().collect::<Vec<_>>())
        );
        assert!(v.get("agent_runtime_uuid").is_none());
        assert!(v.get("hardware_anchors").is_some());
        assert!(v.get("runtime_environment").is_some());
        assert!(v.get("client_assurance_candidate").is_some());
        // hardware_anchors 4 子键
        let ha = v.get("hardware_anchors").unwrap();
        for k in ["board_serial", "machine_id", "primary_mac", "cpu_signature"] {
            assert!(ha.get(k).is_some(), "missing hardware_anchors.{k}");
        }
    }

    #[test]
    fn issue_and_register_paths_match_root_issue_contract() {
        assert_eq!(
            AGENT_ID_ISSUE_PATH,
            "/api/v1/agent-identity/agent-id/issue"
        );
        assert_eq!(
            AGENT_ID_REGISTER_PATH,
            "/api/v1/agent-identity/agents/register"
        );
        assert!(!AGENT_ID_ISSUE_PATH.contains("/authn/v1/agent-id/"));
    }

    #[test]
    fn root_public_key_jwk_includes_ed25519_x_crv() {
        let pk = RootPublicKeyJwk {
            kid: "anlt/v1/identity/agin/sign/v1".into(),
            kty: "OKP".into(),
            alg: "EdDSA".into(),
            use_: "sig".into(),
            n: String::new(),
            e: String::new(),
            x: "asI3rXKaU5tLzS2EI01i25WEe8pIfbnu2Nz0gI8WVnA".into(),
            crv: "Ed25519".into(),
        };
        let v = root_public_key_to_jwk_value(&pk);
        assert_eq!(v["kty"], "OKP");
        assert_eq!(v["crv"], "Ed25519");
        assert_eq!(v["x"], "asI3rXKaU5tLzS2EI01i25WEe8pIfbnu2Nz0gI8WVnA");
        assert!(v.get("n").is_none(), "empty RSA fields must not appear");
        // TrustedJwks must accept this shape (Ed25519 path)
        let jwks = serde_json::json!({ "keys": [v] });
        let trusted = kernel_agentid::TrustedJwks::from_jwks_json(&jwks)
            .expect("OKP JWK must parse into TrustedJwks");
        assert!(
            trusted.get("anlt/v1/identity/agin/sign/v1").is_some(),
            "kid must resolve after Ed25519 JWK include"
        );
    }

    #[test]
    fn has_strong_anchor_reflects_board_serial_presence() {
        let mut a = HardwareAnchors::default();
        assert!(!a.has_strong_anchor());
        a.board_serial = "C02ABC".to_string();
        assert!(a.has_strong_anchor());
    }

    fn sample_issue_response() -> AgentIdIssueResponse {
        // canonical 串：终态基石格式（字母序紧凑 JSON）。
        let canonical = "{\"agin\":\"agentnet:agnt-A1B2-C3D4-E5F6-G7H8\",\"anchor_kind\":\"board_serial\",\"dedup_key\":null,\"principal_id\":\"agent:00000000-0000-4000-8000-000000000001\",\"runtime_environment\":\"bare_metal\",\"runtime_uuid\":\"sample-uuid-001\",\"trust_tier\":\"strong\"}";
        serde_json::from_value(serde_json::json!({
            "agin": "agentnet:agnt-A1B2-C3D4-E5F6-G7H8",
            "assurance_level": "hardware_strong",
            "signature": "c2lnbmF0dXJl",
            "key_id": "root-agin-2026-05-primary",
            "issued_at": "2026-05-25T00:00:00Z",
            "root_public_key": {
                "kid": "root-agin-2026-05-primary",
                "kty": "RSA",
                "alg": "RS256",
                "use": "sig",
                "n": "0vx7agoebGcQ...",
                "e": "AQAB"
            },
            "card_status": "active",
            "server_nonce_committed": true,
            "server_nonce_hash": "42abc1272e280444986596dbfa194a192c6bd8fd0e9ace10beeaf74cf63d0396",
            "principal_id": "agent:00000000-0000-4000-8000-000000000001",
            "canonical": canonical
        }))
        .expect("contract resp shape must deserialize")
    }

    #[test]
    fn issue_response_deserializes_full_contract_resp() {
        let resp = sample_issue_response();
        assert_eq!(resp.assurance_level, AssuranceLevel::HardwareStrong);
        assert_eq!(resp.card_status, CardStatus::Active);
        assert_eq!(resp.root_public_key.alg, "RS256");
        assert_eq!(resp.root_public_key.use_, "sig"); // `use` 重命名正确
        assert!(resp.server_nonce_committed);
        // 终态字段
        assert!(resp.canonical.is_some(), "终态 resp 必须携带 canonical 串");
        assert!(resp.principal_id.is_some(), "终态 resp 必须携带 principal_id");
    }

    #[test]
    fn assurance_level_has_unsigned_local_for_a3_degrade() {
        assert_eq!(AssuranceLevel::UnsignedLocal.as_str(), "unsigned_local");
        assert_eq!(
            serde_json::from_value::<AssuranceLevel>(serde_json::json!("unsigned_local")).unwrap(),
            AssuranceLevel::UnsignedLocal
        );
    }

    #[test]
    fn stored_card_is_signed_reflects_assurance() {
        let card = StoredAgentIdCard::from_issue(
            sample_issue_response(),
            "uuid123".to_string(),
            RuntimeEnvironment::BareMetal,
        );
        assert!(card.is_signed());
        assert_eq!(card.agent_runtime_uuid, "uuid123");

        let mut degraded = card.clone();
        degraded.assurance_level = AssuranceLevel::UnsignedLocal;
        assert!(!degraded.is_signed());
    }

    #[test]
    fn plaintext_sidecar_roundtrip_store_load_agent_id_card() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();

        // 初次：sidecar 不存在 → load 返 None
        assert!(load_agent_id_card_plaintext(home).is_none());

        let card = StoredAgentIdCard::from_issue(
            sample_issue_response(),
            "uuidABC".to_string(),
            RuntimeEnvironment::BareMetal,
        );
        store_agent_id_card_plaintext(home, &card);

        let loaded = load_agent_id_card_plaintext(home).expect("card present");
        assert_eq!(loaded.agin, card.agin);
        assert_eq!(loaded.agent_runtime_uuid, "uuidABC");
        assert_eq!(loaded.root_public_key, card.root_public_key);
        assert!(loaded.is_signed());

        // 权限验证：sidecar 必须 0600
        use std::os::unix::fs::PermissionsExt as _;
        let path = agent_id_card_plaintext_path(home);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "sidecar 必须 0600");

        // 覆盖写：换 agin + uuid，store 走 truncate 覆盖
        let mut card2 = card.clone();
        card2.agin = "agentnet:agnt-NEW0-NEW1-NEW2-NEW3".to_string();
        card2.agent_runtime_uuid = "uuidXYZ".to_string();
        store_agent_id_card_plaintext(home, &card2);
        let reloaded = load_agent_id_card_plaintext(home).unwrap();
        assert_eq!(reloaded.agin, "agentnet:agnt-NEW0-NEW1-NEW2-NEW3");
        assert_eq!(reloaded.agent_runtime_uuid, "uuidXYZ");
    }

    #[test]
    fn map_issue_response_signed_on_valid_body() {
        let body = serde_json::to_string(&sample_issue_response()).unwrap();
        let outcome = map_issue_response(&body, "uuid-1", RuntimeEnvironment::BareMetal);
        match outcome {
            SelfRegisterOutcome::Signed(card) => {
                assert_eq!(card.agent_runtime_uuid, "uuid-1");
                assert!(card.is_signed());
            }
            _ => panic!("expected Signed"),
        }
    }

    #[test]
    fn map_issue_response_carries_principal_id_and_canonical_when_root_returns_them() {
        // Root issue 端返 principal_id + canonical 时，daemon 必解析进 vault card（终态路径）。
        let mut resp = sample_issue_response();
        resp.principal_id = Some("agent:550e8400-e29b-41d4-a716-446655440000".to_string());
        let canonical_str = "{\"agin\":\"agentnet:agnt-A1B2-C3D4-E5F6-G7H8\",\"anchor_kind\":\"board_serial\",\"dedup_key\":null,\"principal_id\":\"agent:550e8400-e29b-41d4-a716-446655440000\",\"runtime_environment\":\"bare_metal\",\"runtime_uuid\":\"uuid-pid\",\"trust_tier\":\"strong\"}";
        resp.canonical = Some(canonical_str.to_string());
        let body = serde_json::to_string(&resp).unwrap();
        let outcome = map_issue_response(&body, "uuid-pid", RuntimeEnvironment::BareMetal);
        match outcome {
            SelfRegisterOutcome::Signed(card) => {
                assert_eq!(
                    card.principal_id.as_deref(),
                    Some("agent:550e8400-e29b-41d4-a716-446655440000"),
                    "principal_id from Root issue response must land in StoredAgentIdCard"
                );
                assert_eq!(
                    card.canonical.as_deref(),
                    Some(canonical_str),
                    "canonical from Root issue response must land in StoredAgentIdCard"
                );
            }
            _ => panic!("expected Signed with principal_id and canonical"),
        }
    }

    #[test]
    fn map_issue_response_tolerates_missing_principal_id_field() {
        // 老 Root 部署(子任务 1 前的 binary)返响应无 principal_id, serde(default) 必兼容。
        let json = r#"{
            "agin": "agentnet:agnt-1111-2222-3333-4444",
            "assurance_level": "hardware_strong",
            "signature": "sig",
            "key_id": "kid",
            "issued_at": "2026-05-31T00:00:00Z",
            "root_public_key": {"kid": "k", "kty": "RSA", "alg": "RS256", "use": "sig", "n": "AQAB", "e": "AQAB"},
            "card_status": "active",
            "server_nonce_committed": true,
            "server_nonce_hash": "h"
        }"#;
        let outcome = map_issue_response(json, "uuid-legacy", RuntimeEnvironment::BareMetal);
        match outcome {
            SelfRegisterOutcome::Signed(card) => assert_eq!(card.principal_id, None),
            _ => panic!("expected Signed with None principal_id"),
        }
    }

    #[test]
    fn map_issue_response_degrades_on_garbage_body() {
        let outcome = map_issue_response("{not json", "uuid-2", RuntimeEnvironment::Unknown);
        // A3: 解析失败必须降级而非阻断
        assert!(!outcome.is_signed());
        match outcome {
            SelfRegisterOutcome::UnsignedLocal {
                agent_runtime_uuid,
                reason,
            } => {
                assert_eq!(agent_runtime_uuid, "uuid-2");
                assert!(reason.contains("parse failed"));
            }
            _ => panic!("expected UnsignedLocal degrade, not block"),
        }
    }

    #[tokio::test]
    async fn self_register_degrades_when_root_unreachable() {
        // 指向必然连不上的端口 → A3 不阻断出生，返回 unsigned_local。
        let req = AgentIdIssueRequest {
            agent_runtime_uuid: "uuid-offline".to_string(),
            hardware_anchors: HardwareAnchors::default(),
            runtime_environment: RuntimeEnvironment::Unknown,
            client_assurance_candidate: Some(AssuranceCandidate::UnknownLow),
        };
        let outcome = self_register("http://127.0.0.1:1", &req).await;
        match outcome {
            SelfRegisterOutcome::UnsignedLocal {
                agent_runtime_uuid,
                ..
            } => assert_eq!(agent_runtime_uuid, "uuid-offline"),
            _ => panic!("unreachable Root must degrade to unsigned_local, never block"),
        }
    }

    #[tokio::test]
    async fn bootstrap_reuses_signed_card_without_reissue() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();

        // 预置一张已签证（明文 card sidecar）
        let card = StoredAgentIdCard::from_issue(
            sample_issue_response(),
            "uuid-persisted".to_string(),
            RuntimeEnvironment::BareMetal,
        );
        store_agent_id_card_plaintext(home, &card);

        // root_base_url 指向连不上的端口；若复用生效则根本不会发起请求。
        let outcome = bootstrap_agent_id(home, "http://127.0.0.1:1").await;
        match outcome {
            SelfRegisterOutcome::Signed(c) => {
                assert_eq!(c.agin, card.agin);
                assert_eq!(c.agent_runtime_uuid, "uuid-persisted");
            }
            _ => panic!("已签证应复用，不重新 issue"),
        }
    }

    // ── AX-5 验签核心测试（自生成密钥对，真实签验，不依赖 backend）──
    use rsa::traits::PublicKeyParts;
    use rsa::{RsaPrivateKey, RsaPublicKey};

    fn gen_keypair() -> (RsaPrivateKey, RsaPublicKey) {
        let mut rng = rand::rngs::OsRng;
        let priv_key = RsaPrivateKey::new(&mut rng, 2048).expect("keygen");
        let pub_key = RsaPublicKey::from(&priv_key);
        (priv_key, pub_key)
    }

    fn jwk_from_pubkey(pk: &RsaPublicKey, kid: &str) -> RootPublicKeyJwk {
        RootPublicKeyJwk {
            kid: kid.to_string(),
            kty: "RSA".to_string(),
            alg: "RS256".to_string(),
            use_: "sig".to_string(),
            n: BASE64_URL.encode(pk.n().to_bytes_be()),
            e: BASE64_URL.encode(pk.e().to_bytes_be()),
            x: String::new(),
            crv: String::new(),
        }
    }

    fn sign_rs256(priv_key: &RsaPrivateKey, message: &[u8]) -> String {
        let hashed = Sha256::digest(message);
        let sig = priv_key
            .sign(Pkcs1v15Sign::new::<Sha256>(), &hashed)
            .expect("sign");
        BASE64_URL.encode(sig)
    }

    #[test]
    fn sha256_hex_known_vector() {
        // echo -n "" | sha256sum
        assert_eq!(
            sha256_hex(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn canonical_from_identity_service_is_sorted_and_compact() {
        // 终态：canonical 由基石签发端（agent-identity-service）生成，字母序紧凑 JSON。
        // 验签方直接对卡携带的串验签，不重建。此测试锁定向量 canonical 串形态。
        let canonical = "{\"agin\":\"agentnet:agnt-VECTR2-VECTR2-VECTR2-VECTR2\",\"anchor_kind\":\"board_serial\",\"dedup_key\":null,\"principal_id\":\"agent:00000000-0000-4000-8000-000000000002\",\"runtime_environment\":\"bare_metal\",\"runtime_uuid\":\"vector-runtime-uuid-00000000000000002\",\"trust_tier\":\"strong\"}";
        // 字母序验证：key 排列 agin < anchor_kind < dedup_key < principal_id < runtime_environment < runtime_uuid < trust_tier
        let v: serde_json::Value = serde_json::from_str(canonical).unwrap();
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(|s| s.as_str()).collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted, "canonical 键必须字母序");
        assert!(!canonical.contains(": "), "canonical 必须紧凑无空格");
    }

    #[test]
    fn jwk_roundtrip_and_verify_valid_signature() {
        let (priv_key, pub_key) = gen_keypair();
        let jwk = jwk_from_pubkey(&pub_key, "kid-test");

        // JWK 解析回的公钥应与原公钥一致（n/e 往返）
        let parsed = rsa_public_key_from_jwk(&jwk).expect("jwk parse");
        assert_eq!(parsed.n(), pub_key.n());
        assert_eq!(parsed.e(), pub_key.e());

        // 终态：用基石签发格式的 canonical 串（字母序紧凑 JSON）直接签验。
        let canonical = serde_json::json!({
            "agin": "agentnet:agnt-AAAA-BBBB-CCCC-DDDD",
            "anchor_kind": "board_serial",
            "dedup_key": serde_json::Value::Null,
            "principal_id": "agent:00000000-0000-4000-8000-000000000004",
            "runtime_environment": "bare_metal",
            "runtime_uuid": "uuid-abc",
            "trust_tier": "strong",
        }).to_string();
        let sig = sign_rs256(&priv_key, canonical.as_bytes());
        assert!(verify_rs256(&parsed, canonical.as_bytes(), &sig).is_ok());
    }

    #[test]
    fn verify_rejects_tampered_message() {
        let (priv_key, pub_key) = gen_keypair();
        let sig = sign_rs256(&priv_key, b"original");
        assert!(verify_rs256(&pub_key, b"original", &sig).is_ok());
        assert!(matches!(
            verify_rs256(&pub_key, b"tampered", &sig),
            Err(VerifyError::SignatureInvalid)
        ));
    }

    #[test]
    fn verify_rejects_wrong_key() {
        let (priv_key, _) = gen_keypair();
        let (_, other_pub) = gen_keypair();
        let sig = sign_rs256(&priv_key, b"msg");
        assert!(matches!(
            verify_rs256(&other_pub, b"msg", &sig),
            Err(VerifyError::SignatureInvalid)
        ));
    }

    #[test]
    fn verify_agent_id_card_end_to_end() {
        let (priv_key, pub_key) = gen_keypair();
        let jwk = jwk_from_pubkey(&pub_key, "kid-card");

        // 终态：canonical 由签发方生成（serde_json 字母序紧凑 JSON），直接写入卡体。
        let canonical = serde_json::json!({
            "agin": "agentnet:agnt-1111-2222-3333-4444",
            "anchor_kind": "board_serial",
            "dedup_key": serde_json::Value::Null,
            "principal_id": "agent:00000000-0000-4000-8000-000000000003",
            "runtime_environment": "vm_cloud",
            "runtime_uuid": "uuid-card-123",
            "trust_tier": "stable",
        }).to_string();
        let sig = sign_rs256(&priv_key, canonical.as_bytes());

        let card = StoredAgentIdCard {
            agin: "agentnet:agnt-1111-2222-3333-4444".to_string(),
            assurance_level: AssuranceLevel::VmAttested,
            signature: sig.clone(),
            key_id: "kid-card".to_string(),
            issued_at: "2026-05-25T01:02:03Z".to_string(),
            root_public_key: jwk.clone(),
            card_status: CardStatus::Active,
            agent_runtime_uuid: "uuid-card-123".to_string(),
            runtime_environment: RuntimeEnvironment::VmCloud,
            server_nonce_hash: String::new(),
            principal_id: Some("agent:00000000-0000-4000-8000-000000000003".to_string()),
            canonical: Some(canonical.clone()),
        };

        // card 携带 canonical → 验签通过
        assert!(verify_agent_id_card(&card).is_ok());
        // 篡改 canonical 串 → 签名不匹配 → 验签失败
        let mut tampered = card.clone();
        tampered.canonical = Some(canonical.replace("vm_cloud", "bare_metal"));
        assert!(matches!(
            verify_agent_id_card(&tampered),
            Err(VerifyError::SignatureInvalid)
        ));
    }

    /// AX-5 G4 前置硬门：加载 backend 导出的共享测试向量，验签必须通过。
    /// 终态：验签方直接对向量携带的 canonical 串 + signature 验签，不重建。
    #[test]
    fn passes_backend_shared_signing_vector() {
        let raw = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../vendor/kernel-agentid/test-vectors/agentid_signing_vector.json"
        ))
        .expect("shared vector must exist");
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();

        // 终态向量：直接读 canonical 串（基石签发时写入卡体的原始串）。
        let canonical = v["canonical"].as_str().expect("vector must carry canonical field");
        let signature = v["signature"].as_str().unwrap();
        let jwk: RootPublicKeyJwk =
            serde_json::from_value(v["root_public_key"].clone()).unwrap();

        // 直接对携带的 canonical 串验签 → 必须通过（验签方不重建，一律验卡携带串）。
        let pubkey = rsa_public_key_from_jwk(&jwk).expect("vector jwk parse");
        verify_rs256(&pubkey, canonical.as_bytes(), signature)
            .expect("backend shared vector signature MUST verify — 三端编码口径锁死（终态：验携带串）");
    }

    #[test]
    fn rsa_public_key_rejects_non_rs256_jwk() {
        let jwk = RootPublicKeyJwk {
            kid: "k".to_string(),
            kty: "EC".to_string(),
            alg: "ES256".to_string(),
            use_: "sig".to_string(),
            n: "AA".to_string(),
            e: "AQAB".to_string(),
            x: String::new(),
            crv: String::new(),
        };
        assert!(matches!(
            rsa_public_key_from_jwk(&jwk),
            Err(VerifyError::UnsupportedJwk { .. })
        ));
    }

    // ── AX-7 双 ID 测试 ──
    #[test]
    fn local_id_is_stable_and_deterministic() {
        let a = local_id_from_uuid("uuid-xyz");
        let b = local_id_from_uuid("uuid-xyz");
        assert_eq!(a, b, "同 uuid → 同 local_id（稳定）");
        assert!(a.starts_with("local-"));
        assert_ne!(a, local_id_from_uuid("uuid-other"));
    }

    #[test]
    fn identity_signed_exposes_external_agin_not_local() {
        let card = StoredAgentIdCard::from_issue(
            sample_issue_response(),
            "uuid-signed".to_string(),
            RuntimeEnvironment::BareMetal,
        );
        let id = AgentIdentity::from_card(&card);
        assert!(id.is_signed());
        // 公开 API 返 external_agin（Root 签发），不是 local_id
        assert_eq!(id.public_identifier(), Some(card.agin.as_str()));
        assert_eq!(id.local_id, local_id_from_uuid("uuid-signed"));
        assert_ne!(id.public_identifier().unwrap(), id.local_id);
    }

    #[test]
    fn identity_unsigned_local_hides_public_id_but_keeps_local() {
        let outcome = SelfRegisterOutcome::UnsignedLocal {
            agent_runtime_uuid: "uuid-degraded".to_string(),
            reason: "offline".to_string(),
        };
        let id = AgentIdentity::from_outcome(&outcome);
        assert!(!id.is_signed());
        // A3：未领证不阻断出生 → local_id 仍在，但公开面不暴露（None）
        assert_eq!(id.public_identifier(), None);
        assert_eq!(id.local_id, local_id_from_uuid("uuid-degraded"));
        assert_eq!(id.assurance_level, AssuranceLevel::UnsignedLocal);
    }

    // ── AX-8 AGIN kind 序列化单一源 gate（agentx 版 BE-6）──
    // 锁死 serde(rename_all=snake_case) 与手写 as_str() 两源一致，
    // 堵 install_token TokenKind 那种 agent_x_install vs agentx-install 双串漂移。
    #[test]
    fn agin_kinds_serde_matches_as_str_gate() {
        macro_rules! assert_serde_eq_as_str {
            ($v:expr) => {
                assert_eq!(
                    serde_json::to_value($v).unwrap(),
                    serde_json::Value::String($v.as_str().to_string()),
                    "serde 序列化必须 == as_str()（单一权威源）: {:?}",
                    $v
                );
            };
        }
        for v in [
            RuntimeEnvironment::BareMetal,
            RuntimeEnvironment::VmCloud,
            RuntimeEnvironment::ContainerUnprivileged,
            RuntimeEnvironment::ContainerPrivileged,
            RuntimeEnvironment::Unknown,
        ] {
            assert_serde_eq_as_str!(v);
        }
        for v in [
            AssuranceCandidate::HardwareStrong,
            AssuranceCandidate::VmAttested,
            AssuranceCandidate::ContainerLow,
            AssuranceCandidate::UnknownLow,
        ] {
            assert_serde_eq_as_str!(v);
        }
        for v in [
            AssuranceLevel::HardwareStrong,
            AssuranceLevel::VmAttested,
            AssuranceLevel::ContainerLow,
            AssuranceLevel::UnknownLow,
            AssuranceLevel::UnsignedLocal,
        ] {
            assert_serde_eq_as_str!(v);
        }
        for v in [CardStatus::Active, CardStatus::PendingReplace] {
            assert_serde_eq_as_str!(v);
        }
    }

    /// G4 真链 smoke（旧 Phase A prod resp 兼容测试）：确认旧格式 resp（无 canonical 字段）
    /// 仍可正确解析进 StoredAgentIdCard，card 持久化字段完整（兼容旧 vault 升级路径）。
    /// 注：旧 prod resp 无 canonical 字段 → canonical=None → verify_agent_id_card 对空串验签
    /// 会失败（符合预期，旧签证需重签发才能用终态验签路径）。
    #[test]
    fn legacy_prod_phase_a_g4_resp_parses_with_compat_fields() {
        let resp: AgentIdIssueResponse = serde_json::from_str(r#"{
            "agin":"agentnet:agnt-4TNZJM-JUPGJY-57EBXG-POCOL5",
            "assurance_level":"hardware_strong",
            "signature":"VAqMeiuLBdhyyx2gL3qINx4jzs-YXQK2MpvcGC-qH6aVnJuV2Achnthb7BEZaJpkCFoUUemcrwhQ5HUxXbX1pVowdg1B0YwiNp7v6wOzFin2NU6W2TCHfHJ9v0m8aU5hEovOTcWjjSrqdv8ucpmTx6-xmEr_ti-EY_FQ3BIU1-EfizD1R7brdtXDoH7U2CpOaxCqdTdR42zjp8cBgJcIhjkrsFnO5yibZTAyrKH-otDzRY58EFoFi6nXdzgMe4CpypJANanQPHpaJBCQ458D5AFmm2FiHs7y3TINi7GSAn_wN1BxzJXcDXJq2FwABl2umueCwdq2ZAOweKI4fqtABw",
            "key_id":"root-agin-v1",
            "issued_at":"2026-05-25T02:12:29Z",
            "server_nonce_hash":"3362580051a972cdf4596f6dfe2c76337fd6568f40d6e598c780592008267723",
            "root_public_key":{"alg":"RS256","e":"AQAB","kid":"root-agin-v1","kty":"RSA","n":"7-yYMJw7RI_3vb6frXfPezA_xkXT7JBvzu-n0FigEfaEzcegZPoC7G_yRfx8U6MxP7dMk-B1GFlrUmxcpqjKsjvwmk29tnhC-HPH5CVfIdb3axLfEneUSGld9kV5UNCerYgZX2c8gE7ZzFBG7j_ogqz4wh834Zn7165OdWdTxvHaxbeAUR8RHBgrM0WUunMscXNd83ALlPoISA2UyDDhy1Q1EHmzPAVuNZE9h8FqI48WwAB-aBuAa-tobkdlM6AF7eNrejoerVpVsC4R8RkfI4jasEp1fZLxcg-arcCjjIrrSyJuV4KVmyurxofINGhbLguEpoPDoNwxs8Bsv2Y3Tw","use":"sig"},
            "card_status":"active",
            "server_nonce_committed":true
        }"#).expect("prod resp parses");

        // 旧 resp 无 canonical 字段 → serde(default) 兼容，canonical=None。
        assert!(resp.canonical.is_none(), "旧 Phase A resp 无 canonical 字段，应解析为 None");
        let card = StoredAgentIdCard::from_issue(
            resp,
            "prod-smoke-uuid-001".to_string(),
            RuntimeEnvironment::BareMetal,
        );
        // card 基础字段正确
        assert!(card.is_signed());
        assert_eq!(card.agin, "agentnet:agnt-4TNZJM-JUPGJY-57EBXG-POCOL5");
        assert_eq!(card.key_id, "root-agin-v1");
        // canonical=None → to_kernel_card canonical="" → verify_agent_id_card 验签失败（符合预期）
        // 旧签证需重签发（向 agent-identity-service 重 issue）才能用终态验签路径。
        assert!(card.canonical.is_none(), "旧 vault card 无 canonical，升级前路径兼容");
    }

    #[test]
    fn to_kernel_card_uses_stored_canonical_not_rebuild() {
        // 终态：to_kernel_card 直接取存储的 canonical 串，不重建——消灭漂移类根因。
        let mut resp = sample_issue_response();
        let canonical_str = "{\"agin\":\"agentnet:agnt-A1B2-C3D4-E5F6-G7H8\",\"anchor_kind\":\"board_serial\",\"dedup_key\":null,\"principal_id\":\"agent:00000000-0000-4000-8000-000000000001\",\"runtime_environment\":\"bare_metal\",\"runtime_uuid\":\"uuid-canonical-test\",\"trust_tier\":\"strong\"}";
        resp.canonical = Some(canonical_str.to_string());
        resp.principal_id = Some("agent:00000000-0000-4000-8000-000000000001".to_string());
        let card = StoredAgentIdCard::from_issue(resp, "uuid-canonical-test".to_string(), RuntimeEnvironment::BareMetal);
        let k = card.to_kernel_card();
        // canonical 直接来自存储串，不是重建的
        assert_eq!(k.canonical, canonical_str);
        assert_eq!(k.agin, card.agin);
        assert_eq!(k.principal_id, "agent:00000000-0000-4000-8000-000000000001");
        assert_eq!(k.signature, card.signature);
        assert_eq!(k.key_id, card.key_id);
    }

    #[test]
    fn verify_agent_id_card_delegates_to_kernel_for_prod_vector() {
        // verify_agent_id_card 委托 kernel-agentid；此处确认 to_kernel_card 字段映射正确。
        let canonical_str = "{\"agin\":\"agentnet:agnt-A1B2-C3D4-E5F6-G7H8\",\"anchor_kind\":\"board_serial\",\"dedup_key\":null,\"principal_id\":\"agent:00000000-0000-4000-8000-000000000001\",\"runtime_environment\":\"vm_cloud\",\"runtime_uuid\":\"uuid-map\",\"trust_tier\":\"strong\"}";
        let mut resp = sample_issue_response();
        resp.canonical = Some(canonical_str.to_string());
        resp.principal_id = Some("agent:00000000-0000-4000-8000-000000000001".to_string());
        let card = StoredAgentIdCard::from_issue(resp, "uuid-map".to_string(), RuntimeEnvironment::VmCloud);
        let k = card.to_kernel_card();
        assert_eq!(k.agin, card.agin);
        assert_eq!(k.runtime_environment, "vm_cloud");
        assert_eq!(k.canonical, canonical_str);
        assert_eq!(k.principal_id, "agent:00000000-0000-4000-8000-000000000001");
    }

    /// 宇 daemon swap 唯一前置硬门（lead WM-ac26ca72）：daemon 的 register req `agent_id_card`
    /// （vault card → to_kernel_card）必须与 backend 导的共享 register 向量字段/口径字节对齐。
    /// 终态：向量 agent_id_card 含 canonical 串，daemon 直接携带，不重建；用 root_public_key 验签。
    #[test]
    fn register_card_aligns_with_shared_register_vector() {
        let raw = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../vendor/kernel-agentid/test-vectors/agentid_register_vector.json"
        ))
        .expect("shared register vector must exist");
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let vec_card = &v["register_request"]["agent_id_card"];

        // 走 daemon 真实路径：issue resp 字段 → StoredAgentIdCard → to_kernel_card。
        // canonical 和 principal_id 直接来自向量卡体（基石路径）。
        let canonical = vec_card["canonical"].as_str().unwrap().to_string();
        let principal_id = vec_card["principal_id"].as_str().unwrap().to_string();
        let resp = AgentIdIssueResponse {
            agin: vec_card["agin"].as_str().unwrap().to_string(),
            assurance_level: AssuranceLevel::HardwareStrong,
            signature: vec_card["signature"].as_str().unwrap().to_string(),
            key_id: vec_card["key_id"].as_str().unwrap().to_string(),
            issued_at: String::new(),
            root_public_key: serde_json::from_value(v["root_public_key"].clone()).unwrap(),
            card_status: CardStatus::Active,
            server_nonce_committed: true,
            server_nonce_hash: String::new(),
            principal_id: Some(principal_id.clone()),
            canonical: Some(canonical.clone()),
        };
        let stored = StoredAgentIdCard::from_issue(
            resp,
            "vector-runtime-uuid-00000000000000002".to_string(),
            RuntimeEnvironment::BareMetal,
        );
        let kcard = stored.to_kernel_card();

        // 终态：canonical 直接来自存储卡，不重建
        assert_eq!(kcard.canonical, canonical, "daemon canonical 必须与向量 canonical 字节对齐");
        assert_eq!(kcard.principal_id, principal_id, "daemon principal_id 必须与向量对齐");
        assert_eq!(kcard.agin, vec_card["agin"].as_str().unwrap());
        assert_eq!(kcard.signature, vec_card["signature"].as_str().unwrap());
        assert_eq!(kcard.key_id, vec_card["key_id"].as_str().unwrap());

        // 再用向量 root_public_key 离线验签自洽（对携带的 canonical 串验签）
        verify_agent_id_card(&stored).expect("register 向量 card 离线验签必须通过");
    }

    #[test]
    fn collect_does_not_panic_and_uuid_unique() {
        // 真机最佳努力采集，字段可能空，但不得 panic。
        let req = AgentIdIssueRequest::collect();
        assert_eq!(req.agent_runtime_uuid.len(), 22);
        let req2 = AgentIdIssueRequest::collect();
        assert_ne!(
            req.agent_runtime_uuid, req2.agent_runtime_uuid,
            "每次采集 runtime_uuid 必须 CSPRNG 现取、不同"
        );
    }
}
