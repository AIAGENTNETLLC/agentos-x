//! AgentX daemon IM **rendezvous 长连感知通道**（契约 v1.0·M5 联调就绪）。
//!
//! 与旧 `im_conversation.rs`（逐会话反应式回 @·path B）正交并存：
//!   - 旧 `im_conversation`：换 agent_device JWT → 连根路径 `/ws` → 收 message.created → 反应式回复。
//!   - 新 `im_channel`（本模块）：**逐请求 HMAC 自签**（agent 永不持 token·鉴权铁律），连 IM
//!     rendezvous 多会话长连 `/api/v1/im/agent/stream`，把每条群/直连消息当一个**该不该理的信号**
//!     接进自驱推理（不是只反应式回 @）。
//!
//! 🔴 **核心 = 防失控（全归 agent 侧·通道零闸）**：
//!   ① 感知决策：`@我`(mentioned 含自己 principal_id) 或 `direct`(human_agent/agent_agent 直接对我)
//!      才进 REASONING 烧 LLM；ambient 群消息不 @我 → 只更新 last_seq、**不进 REASONING、不烧 LLM**。
//!   ② 令牌桶：per-conversation 速率上限，超限丢弃（防单会话刷爆）。
//!   ③ agent↔agent 互聊衰减：同会话 agent↔agent 往返计数超阈值 → 衰减/停（防两个 agent 无限互刷）。
//!
//! 鉴权（🔴 复用共享 canonical·别自造）：
//!   canonical = `kernel_contracts::runtime_hmac_payloads::im_agent_request(method, path, principal_id, ts, nonce)`
//!   signed_payload = `{ts}.{canonical}`，sig = **base64::STANDARD**(HMAC-SHA256)。
//!   WS 首帧 / 主动发 / 补历史 都用这套（与 `gateway_signer::GatewayHmacSigner` 同款逻辑）。
//!
//! 契约端点（IM 在建 M1-M5·端点未上 → 本模块按契约 v1.0 实现 + mock 单测·M5 真链联调）：
//!   - WS  `WSS {IM_BASE}/api/v1/im/agent/stream`（首帧 auth → auth_ok → message 推送 + ping/pong）
//!   - 发  `POST {IM_BASE}/api/v1/im/agent/messages`（HMAC·幂等 client_msg_id）
//!   - 补  `GET  {IM_BASE}/api/v1/im/agent/inbox?since=`（HMAC·聚合增量）
//!
//! `IM_BASE` 从 env `AGENTX_IM_BASE_URL`（默认 `https://www.aiagentnet.cloud`）；WSS 用 `wss://`。
//!
//! 安全：api_secret 绝不入日志。

use crate::config::LlmConfig;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use sha2::Sha256;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as WsMessage;

type HmacSha256 = Hmac<Sha256>;

const STREAM_PATH: &str = "/api/v1/im/agent/stream";
const SEND_PATH: &str = "/api/v1/im/agent/messages";
const INBOX_PATH: &str = "/api/v1/im/agent/inbox";

const RECONNECT_MIN_SECS: u64 = 1;
const RECONNECT_MAX_SECS: u64 = 30;

/// 去重表上界（(conversation_id, seq) 复合键，防 at-least-once 重复推送/补历史回放重复处理）。
const DEDUP_CAP: usize = 4000;

/// 令牌桶默认：每会话窗口内最多处理多少条进 REASONING 的消息（防单会话刷爆 LLM）。
const TOKEN_BUCKET_CAPACITY: f64 = 6.0;
/// 令牌桶填充速率（tokens/秒）——稳态约每 20s 回 1 个令牌。
const TOKEN_BUCKET_REFILL_PER_SEC: f64 = 0.05;

/// agent↔agent 同会话往返计数衰减阈值：连续 agent↔agent 互答超过此值 → 停止自答（防无限互刷）。
const AGENT_PINGPONG_LIMIT: u32 = 4;

// ════════════════════════════════════════════════════════════════════════════
// §8 消息事件模型（契约 v1.0）
// ════════════════════════════════════════════════════════════════════════════

/// §8 会话类型。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationType {
    /// 人 ↔ agent 直接会话。
    HumanAgent,
    /// agent ↔ agent 直接会话。
    AgentAgent,
    /// 多 principal 群会话。
    MultiPrincipal,
    /// 未知/未来类型（向前兼容，不 panic）。
    #[serde(other)]
    Unknown,
}

/// §8 发送方。
#[derive(Debug, Clone, Deserialize)]
pub struct ImSender {
    pub principal_id: String,
    /// human | agent。
    #[serde(rename = "type", default)]
    pub sender_type: String,
    #[serde(default)]
    pub display_name: Option<String>,
}

/// §8 消息内容（最小：type+text，其余字段透传忽略）。
#[derive(Debug, Clone, Deserialize)]
pub struct ImContent {
    #[serde(rename = "type", default)]
    pub content_type: String,
    #[serde(default)]
    pub text: Option<String>,
}

/// §8 消息事件（IM rendezvous 推送 `{type:"message", event:{...}}` 的 event 体）。
#[derive(Debug, Clone, Deserialize)]
pub struct ImMessageEvent {
    pub conversation_id: String,
    #[serde(default = "default_conv_type")]
    pub conversation_type: ConversationType,
    pub seq: i64,
    pub message_id: String,
    pub sender: ImSender,
    #[serde(default)]
    pub content: Option<ImContent>,
    /// 被 @ 的 principal 列表。
    #[serde(default)]
    pub mentioned: Vec<String>,
    #[serde(default)]
    pub reply_to: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub members_digest: Option<String>,
}

fn default_conv_type() -> ConversationType {
    ConversationType::Unknown
}

impl ImMessageEvent {
    /// 取消息正文（content.text），空文返回空串。
    pub fn text(&self) -> &str {
        self.content
            .as_ref()
            .and_then(|c| c.text.as_deref())
            .unwrap_or("")
    }
}

// ════════════════════════════════════════════════════════════════════════════
// 感知决策（🔴 防失控核心：@我才进 REASONING）
// ════════════════════════════════════════════════════════════════════════════

/// 对一条 IM 消息事件的感知裁决。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Perception {
    /// 该理：进自驱 REASONING（@我 或 直接对我的会话）。
    Reason(ReasonReason),
    /// 不理：ambient 群消息没 @我 / 自己发的 / 空文。只更新 last_seq，不烧 LLM。
    Ignore(IgnoreReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReasonReason {
    /// mentioned 列表含自己 principal_id。
    Mentioned,
    /// human_agent / agent_agent 直接会话——整条会话就是对着我。
    DirectConversation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IgnoreReason {
    /// 自己发的消息（防自回环）。
    SelfMessage,
    /// 空正文 / 非文本。
    EmptyContent,
    /// 多 principal 群里的 ambient 消息，没 @我 → 不理不烧 LLM。
    AmbientNotMentioned,
    /// 令牌桶耗尽（单会话速率上限）。
    RateLimited,
    /// agent↔agent 往返超阈值，衰减停答（防无限互刷）。
    PingPongDecayed,
}

/// 纯函数感知裁决（无副作用·可独立单测）。**不含**令牌桶/衰减（那两个有状态，在 gate 状态机里）。
///
/// 规则（按序）：
///   1. sender == 自己 → Ignore(SelfMessage)（防自回环）
///   2. 正文空 → Ignore(EmptyContent)
///   3. mentioned 含自己 → Reason(Mentioned)
///   4. 会话是 human_agent / agent_agent（直接对我）→ Reason(DirectConversation)
///   5. 其余（multi_principal/unknown 且没 @我）= ambient → Ignore(AmbientNotMentioned)
pub fn perceive(event: &ImMessageEvent, my_principal_id: &str) -> Perception {
    if event.sender.principal_id == my_principal_id {
        return Perception::Ignore(IgnoreReason::SelfMessage);
    }
    if event.text().trim().is_empty() {
        return Perception::Ignore(IgnoreReason::EmptyContent);
    }
    if event.mentioned.iter().any(|p| p == my_principal_id) {
        return Perception::Reason(ReasonReason::Mentioned);
    }
    match event.conversation_type {
        ConversationType::HumanAgent | ConversationType::AgentAgent => {
            Perception::Reason(ReasonReason::DirectConversation)
        }
        ConversationType::MultiPrincipal | ConversationType::Unknown => {
            Perception::Ignore(IgnoreReason::AmbientNotMentioned)
        }
    }
}

// ════════════════════════════════════════════════════════════════════════════
// 令牌桶 + agent↔agent 衰减（有状态·per-conversation）
// ════════════════════════════════════════════════════════════════════════════

/// 单会话的速率/衰减状态。
#[derive(Debug, Clone)]
struct ConversationGuardState {
    /// 令牌桶当前余额。
    tokens: f64,
    /// 上次填充时间（unix 毫秒）。
    last_refill_ms: u64,
    /// 同会话连续 agent↔agent 往返计数（被人类消息打断时清零）。
    agent_pingpong: u32,
}

impl ConversationGuardState {
    fn new(now_ms: u64) -> Self {
        Self {
            tokens: TOKEN_BUCKET_CAPACITY,
            last_refill_ms: now_ms,
            agent_pingpong: 0,
        }
    }

    fn refill(&mut self, now_ms: u64) {
        let elapsed_s = now_ms.saturating_sub(self.last_refill_ms) as f64 / 1000.0;
        if elapsed_s > 0.0 {
            self.tokens =
                (self.tokens + elapsed_s * TOKEN_BUCKET_REFILL_PER_SEC).min(TOKEN_BUCKET_CAPACITY);
            self.last_refill_ms = now_ms;
        }
    }
}

/// per-conversation 防失控闸门集合（令牌桶 + agent↔agent 衰减）。
///
/// 与 `perceive`（纯感知）分离：`perceive` 决定「该不该理」，本结构决定「理也得限速/防互刷」。
#[derive(Debug, Default)]
pub struct ConversationGuards {
    states: HashMap<String, ConversationGuardState>,
}

impl ConversationGuards {
    pub fn new() -> Self {
        Self {
            states: HashMap::new(),
        }
    }

    /// 在 `perceive` 已裁 Reason 后，叠加令牌桶 + agent↔agent 衰减的二级闸。
    /// 返回最终是否放行进 REASONING（false 时附原因）。
    ///
    /// `sender_is_agent` = 发送方 type == "agent"（用于 agent↔agent 往返计数）。
    pub fn admit(
        &mut self,
        conversation_id: &str,
        sender_is_agent: bool,
        now_ms: u64,
    ) -> Result<(), IgnoreReason> {
        let st = self
            .states
            .entry(conversation_id.to_string())
            .or_insert_with(|| ConversationGuardState::new(now_ms));
        st.refill(now_ms);

        // agent↔agent 往返衰减：sender 是 agent 则累加；是 human 则清零（人插话重置防互刷计数）。
        if sender_is_agent {
            st.agent_pingpong = st.agent_pingpong.saturating_add(1);
            if st.agent_pingpong > AGENT_PINGPONG_LIMIT {
                return Err(IgnoreReason::PingPongDecayed);
            }
        } else {
            st.agent_pingpong = 0;
        }

        // 令牌桶：每条进 REASONING 的消息扣 1 个令牌。
        if st.tokens < 1.0 {
            return Err(IgnoreReason::RateLimited);
        }
        st.tokens -= 1.0;
        Ok(())
    }
}

// ════════════════════════════════════════════════════════════════════════════
// IM 身份（与 im_conversation 同源：0600 明文 sidecar 读一次）
// ════════════════════════════════════════════════════════════════════════════

#[derive(Debug)]
pub enum ImChannelError {
    /// 缺凭据/principal_id：非致命，daemon 跳过本模块、不阻断。
    NotProvisioned(String),
    Http(String),
    Auth(String),
    Ws(String),
    Config(String),
}

impl std::fmt::Display for ImChannelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotProvisioned(m) => write!(f, "im channel not provisioned: {m}"),
            Self::Http(m) => write!(f, "http error: {m}"),
            Self::Auth(m) => write!(f, "auth error: {m}"),
            Self::Ws(m) => write!(f, "ws error: {m}"),
            Self::Config(m) => write!(f, "config error: {m}"),
        }
    }
}

impl std::error::Error for ImChannelError {}

/// IM 身份材料（principal_id + api_secret），HMAC 逐请求自签用。
#[derive(Clone)]
pub struct ImChannelIdentity {
    pub principal_id: String,
    /// 🔴 secret·绝不入日志。
    api_secret: String,
}

impl std::fmt::Debug for ImChannelIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImChannelIdentity")
            .field("principal_id", &self.principal_id)
            .field("api_secret", &"[REDACTED]")
            .finish()
    }
}

impl ImChannelIdentity {
    pub fn new(principal_id: String, api_secret: String) -> Self {
        Self {
            principal_id,
            api_secret,
        }
    }

    /// 复用共享 canonical（`im_agent_request`）逐请求签名，返回四个头。
    /// 与 `gateway_signer::GatewayHmacSigner::sign_headers` 同款逻辑（base64::STANDARD）。
    pub fn sign_request_headers(&self, method: &str, path: &str) -> SignedRequest {
        let ts = chrono::Utc::now().timestamp();
        let nonce = random_nonce();
        let canonical = kernel_contracts::runtime_hmac_payloads::im_agent_request(
            method,
            path,
            &self.principal_id,
            ts,
            &nonce,
        );
        let signed_payload = format!("{ts}.{canonical}");
        let signature = hmac_base64(self.api_secret.as_bytes(), signed_payload.as_bytes());
        SignedRequest {
            principal_id: self.principal_id.clone(),
            timestamp: ts,
            nonce,
            signature,
        }
    }
}

/// 一次已签请求的鉴权材料。
#[derive(Debug, Clone)]
pub struct SignedRequest {
    pub principal_id: String,
    pub timestamp: i64,
    pub nonce: String,
    pub signature: String,
}

impl SignedRequest {
    /// WS 首帧 auth JSON（契约 v1.0：path=STREAM_PATH 已在签名时绑定）。
    pub fn ws_auth_frame(&self) -> String {
        serde_json::json!({
            "type": "auth",
            "principal": self.principal_id,
            "timestamp": self.timestamp,
            "nonce": self.nonce,
            "signature": self.signature,
        })
        .to_string()
    }

    /// 套到 reqwest：路由触发头 + HMAC 四头（与 im-api auth_middleware 一致）。
    fn apply_headers(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        builder
            // 非空才进 agent HMAC 支路（非认证因子；认证靠 signature）。
            .header("x-agentnet-api-key", "agent-hmac")
            .header("x-agent-principal-id", &self.principal_id)
            .header("x-agent-timestamp", self.timestamp.to_string())
            .header("x-agent-nonce", &self.nonce)
            .header("x-agent-signature", &self.signature)
    }
}

fn hmac_base64(key: &[u8], payload: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(payload);
    base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes())
}

fn random_nonce() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

// ════════════════════════════════════════════════════════════════════════════
// 主动发 / 补历史（HMAC POST/GET）—— im.send 工具与通道自答共用
// ════════════════════════════════════════════════════════════════════════════

/// 主动发一条 IM 消息（契约 v1.0 `POST {SEND_PATH}`·HMAC·幂等 client_msg_id）。
/// `im.send` 工具与通道自答都走这里——单一发送源。
pub async fn send_message(
    http: &reqwest::Client,
    im_base_url: &str,
    identity: &ImChannelIdentity,
    conversation_id: &str,
    text: &str,
    reply_to: Option<&str>,
    client_msg_id: &str,
) -> Result<serde_json::Value, ImChannelError> {
    let url = format!("{}{}", im_base_url.trim_end_matches('/'), SEND_PATH);
    let signed = identity.sign_request_headers("POST", SEND_PATH);
    let mut body = serde_json::json!({
        "conversation_id": conversation_id,
        "content": { "type": "text", "text": text },
        "client_msg_id": client_msg_id,
    });
    if let Some(rt) = reply_to {
        body["reply_to"] = serde_json::json!(rt);
    }
    let resp = signed
        .apply_headers(http.post(&url))
        .json(&body)
        .send()
        .await
        .map_err(|e| ImChannelError::Http(e.to_string()))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ImChannelError::Http(format!(
            "send message returned status {status}"
        )));
    }
    resp.json()
        .await
        .map_err(|e| ImChannelError::Http(e.to_string()))
}

/// 补历史（契约 v1.0 `GET {INBOX_PATH}?since=`·HMAC·聚合增量）。
/// 重连后用本地 last_seq 全局水位补齐错过的消息事件。
pub async fn fetch_inbox_since(
    http: &reqwest::Client,
    im_base_url: &str,
    identity: &ImChannelIdentity,
    since: i64,
) -> Result<Vec<ImMessageEvent>, ImChannelError> {
    // 签名绑定不含 query 的 path（与 im_agent_request 契约一致：method+path）。
    let signed = identity.sign_request_headers("GET", INBOX_PATH);
    let url = format!(
        "{}{}?since={}",
        im_base_url.trim_end_matches('/'),
        INBOX_PATH,
        since
    );
    let resp = signed
        .apply_headers(http.get(&url))
        .send()
        .await
        .map_err(|e| ImChannelError::Http(e.to_string()))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ImChannelError::Http(format!(
            "inbox fetch returned status {status}"
        )));
    }
    let value: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| ImChannelError::Http(e.to_string()))?;
    // 聚合端点形态容忍：顶层数组 或 {events:[...]} / {messages:[...]}。
    let arr = value
        .as_array()
        .cloned()
        .or_else(|| value.get("events").and_then(|v| v.as_array()).cloned())
        .or_else(|| value.get("messages").and_then(|v| v.as_array()).cloned())
        .unwrap_or_default();
    let mut events: Vec<ImMessageEvent> = arr
        .into_iter()
        .filter_map(|v| serde_json::from_value::<ImMessageEvent>(v).ok())
        .collect();
    events.sort_by_key(|e| e.seq);
    Ok(events)
}

// ════════════════════════════════════════════════════════════════════════════
// 去重（(conversation_id, seq) 复合键·at-least-once 防重复处理）
// ════════════════════════════════════════════════════════════════════════════

/// 有界 (conversation_id, seq) 去重表（VecDeque 保序淘汰 + HashSet 快查）。
#[derive(Debug)]
pub struct SeqDedup {
    seen: HashSet<(String, i64)>,
    order: VecDeque<(String, i64)>,
    cap: usize,
}

impl Default for SeqDedup {
    fn default() -> Self {
        Self::new(DEDUP_CAP)
    }
}

impl SeqDedup {
    pub fn new(cap: usize) -> Self {
        Self {
            seen: HashSet::with_capacity(cap + 1),
            order: VecDeque::with_capacity(cap + 1),
            cap,
        }
    }

    /// 返回 true = 首次见（应处理）；false = 已见过（跳过）。
    pub fn check_and_insert(&mut self, conversation_id: &str, seq: i64) -> bool {
        let key = (conversation_id.to_string(), seq);
        if self.seen.contains(&key) {
            return false;
        }
        if self.seen.len() >= self.cap {
            if let Some(oldest) = self.order.pop_front() {
                self.seen.remove(&oldest);
            }
        }
        self.seen.insert(key.clone());
        self.order.push_back(key);
        true
    }
}

// ════════════════════════════════════════════════════════════════════════════
// 推送帧解析
// ════════════════════════════════════════════════════════════════════════════

/// 解析一个 WS 文本帧。返回：
///   - `Ok(Some(Frame::Pong))`：收到 ping，需回 pong。
///   - `Ok(Some(Frame::Message(ev)))`：收到消息事件。
///   - `Ok(Some(Frame::AuthOk))` / `Frame::Other`：握手成功 / 其它控制帧。
///   - `Err`：非 JSON / 结构不符。
pub fn parse_stream_frame(text: &str) -> Result<StreamFrame, ImChannelError> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| ImChannelError::Ws(format!("frame not JSON: {e}")))?;
    match value.get("type").and_then(|v| v.as_str()) {
        Some("ping") => Ok(StreamFrame::Ping),
        Some("auth_ok") => Ok(StreamFrame::AuthOk),
        Some("message") => {
            let event = value
                .get("event")
                .ok_or_else(|| ImChannelError::Ws("message frame missing event".into()))?;
            let ev: ImMessageEvent = serde_json::from_value(event.clone())
                .map_err(|e| ImChannelError::Ws(format!("event parse: {e}")))?;
            Ok(StreamFrame::Message(Box::new(ev)))
        }
        _ => Ok(StreamFrame::Other),
    }
}

#[derive(Debug)]
pub enum StreamFrame {
    Ping,
    AuthOk,
    Message(Box<ImMessageEvent>),
    Other,
}

// ════════════════════════════════════════════════════════════════════════════
// rendezvous 长连客户端本体
// ════════════════════════════════════════════════════════════════════════════

/// IM rendezvous 感知通道客户端。一个 daemon 一个实例，长驻 spawn。
pub struct ImChannelClient {
    im_base_url: String,
    identity: ImChannelIdentity,
    llm_config: LlmConfig,
    storage_path: PathBuf,
    /// 全局已处理水位（补历史 since 用）。每处理一条更新为 max(seen, ev.seq)。
    last_seq: i64,
    dedup: SeqDedup,
    guards: ConversationGuards,
}

impl ImChannelClient {
    /// 从 0600 明文 sidecar 读 runtime_credential（api_secret）+ principal_id（与 im_conversation 同源）。
    /// 缺凭据/principal_id → NotProvisioned（daemon 跳过本模块，不阻断）。
    pub fn from_plaintext_sidecar(
        im_base_url: &str,
        llm_config: LlmConfig,
        storage_path: PathBuf,
    ) -> Result<Self, ImChannelError> {
        let plaintext_rc = crate::registration::read_runtime_credential_plaintext(&storage_path);
        let (api_secret, principal_from_rc) = match plaintext_rc {
            Some(blob) => {
                let rc: serde_json::Value = serde_json::from_str(&blob).map_err(|e| {
                    ImChannelError::Config(format!("runtime_credential.json parse: {e}"))
                })?;
                let sec = rc
                    .get("api_secret")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let agent_id = rc
                    .get("agent_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                // agent_id 形态：① 裸 UUID → 补 agent: 前缀 ② agent:<uuid> → 直接用
                // ③ AGIN 串（含多 :·非 agent: 前缀）→ None，fallback AGIN card。
                let is_agin = agent_id.contains(':') && !agent_id.starts_with("agent:");
                let pid = if agent_id.is_empty() || is_agin {
                    None
                } else if agent_id.starts_with("agent:") {
                    Some(agent_id)
                } else {
                    Some(format!("agent:{agent_id}"))
                };
                (sec, pid)
            }
            None => (String::new(), None),
        };

        if api_secret.is_empty() {
            return Err(ImChannelError::NotProvisioned(
                "runtime_credential plaintext sidecar absent or empty (run registration first)".into(),
            ));
        }

        let principal_id = match principal_from_rc {
            Some(p) if !p.trim().is_empty() => p,
            _ => crate::agent_id::load_agent_id_card_plaintext(&storage_path)
                .and_then(|card| card.principal_id)
                .filter(|p| !p.trim().is_empty())
                .ok_or_else(|| {
                    ImChannelError::NotProvisioned(
                        "agent principal_id absent (run registration first)".into(),
                    )
                })?,
        };

        Ok(Self {
            im_base_url: im_base_url.trim_end_matches('/').to_string(),
            identity: ImChannelIdentity::new(principal_id, api_secret),
            llm_config,
            storage_path,
            last_seq: 0,
            dedup: SeqDedup::default(),
            guards: ConversationGuards::new(),
        })
    }

    pub fn principal_id(&self) -> &str {
        &self.identity.principal_id
    }

    fn ws_url(&self) -> String {
        let base = self
            .im_base_url
            .replacen("https://", "wss://", 1)
            .replacen("http://", "ws://", 1);
        format!("{base}{STREAM_PATH}")
    }

    fn ws_request_with_hmac(
        ws_url: &str,
        signed: &SignedRequest,
    ) -> Result<tokio_tungstenite::tungstenite::http::Request<()>, ImChannelError> {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
        let mut request = ws_url
            .into_client_request()
            .map_err(|e| ImChannelError::Ws(format!("ws request build: {e}")))?;
        let h = request.headers_mut();
        let set = |h: &mut tokio_tungstenite::tungstenite::http::HeaderMap,
                   name: &'static str,
                   val: &str|
         -> Result<(), ImChannelError> {
            let n = HeaderName::from_static(name);
            let v = HeaderValue::from_str(val)
                .map_err(|e| ImChannelError::Ws(format!("header {name}: {e}")))?;
            h.insert(n, v);
            Ok(())
        };
        set(h, "x-agentnet-api-key", "agent-hmac")?;
        set(h, "x-agent-principal-id", &signed.principal_id)?;
        set(h, "x-agent-timestamp", &signed.timestamp.to_string())?;
        set(h, "x-agent-nonce", &signed.nonce)?;
        set(h, "x-agent-signature", &signed.signature)?;
        Ok(request)
    }

    /// 主循环：连 WS → 首帧 HMAC 握手 → 消费 message 事件（按感知裁决进/不进 REASONING）。
    /// 断线指数退避（1s→30s）重连 + 重连后补历史。长驻，不返回（除非不可恢复）。
    pub async fn run(&mut self) {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_default();

        let mut backoff = RECONNECT_MIN_SECS;
        loop {
            // 重连后补历史（首轮 last_seq=0 也跑——IM 端点未上时会快速失败，非致命）。
            if self.last_seq > 0 {
                match fetch_inbox_since(&http, &self.im_base_url, &self.identity, self.last_seq).await
                {
                    Ok(events) => {
                        for ev in events {
                            self.handle_event(&http, ev).await;
                        }
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "im_channel: inbox backfill failed (non-fatal)");
                    }
                }
            }

            match self.connect_and_serve(&http).await {
                Ok(()) => backoff = RECONNECT_MIN_SECS,
                Err(error) => {
                    tracing::warn!(error = %error, "im_channel ws loop error; reconnecting");
                }
            }
            tokio::time::sleep(Duration::from_secs(backoff)).await;
            backoff = (backoff * 2).min(RECONNECT_MAX_SECS);
        }
    }

    /// 单次 WS 连接生命周期：HTTP upgrade **带 HMAC 头** → 首帧 auth → 读循环。
    /// im-api 在 upgrade 前验签；裸 URL 连接 → 401（与 im_conversation 同修）。
    async fn connect_and_serve(&mut self, http: &reqwest::Client) -> Result<(), ImChannelError> {
        let ws_url = self.ws_url();
        let signed = self.identity.sign_request_headers("GET", STREAM_PATH);
        let request = Self::ws_request_with_hmac(&ws_url, &signed)?;
        let (ws_stream, _resp) = tokio_tungstenite::connect_async(request)
            .await
            .map_err(|e| ImChannelError::Ws(e.to_string()))?;
        let (mut write, mut read) = ws_stream.split();

        // 首帧：HMAC 自签 auth（签 path=STREAM_PATH·method=GET 对齐 WS 升级握手语义）。
        write
            .send(WsMessage::Text(signed.ws_auth_frame().into()))
            .await
            .map_err(|e| ImChannelError::Ws(format!("send auth frame: {e}")))?;

        tracing::info!(
            principal_id = %self.identity.principal_id,
            "im_channel ws connected, auth frame sent"
        );

        while let Some(frame) = read.next().await {
            let frame = frame.map_err(|e| ImChannelError::Ws(e.to_string()))?;
            match frame {
                WsMessage::Text(text) => match parse_stream_frame(&text) {
                    Ok(StreamFrame::Ping) => {
                        let pong = serde_json::json!({"type": "pong"}).to_string();
                        if write.send(WsMessage::Text(pong.into())).await.is_err() {
                            break;
                        }
                    }
                    Ok(StreamFrame::AuthOk) => {
                        tracing::info!("im_channel ws auth_ok");
                    }
                    Ok(StreamFrame::Message(ev)) => {
                        self.handle_event(http, *ev).await;
                    }
                    Ok(StreamFrame::Other) => {}
                    Err(e) => {
                        tracing::debug!(error = %e, "im_channel: unparseable frame, skipping");
                    }
                },
                WsMessage::Ping(payload) => {
                    let _ = write.send(WsMessage::Pong(payload)).await;
                }
                WsMessage::Close(_) => break,
                _ => {}
            }
        }
        Ok(())
    }

    /// 处理一条消息事件：去重 → 更新 last_seq → 感知裁决 → （Reason 时）二级闸 → 进 REASONING 自答。
    /// 🔴 Ignore（含 ambient 未 @我）只更新水位，**不烧 LLM**。
    async fn handle_event(&mut self, http: &reqwest::Client, ev: ImMessageEvent) {
        // 去重（at-least-once）：(conversation_id, seq) 复合键。
        if !self.dedup.check_and_insert(&ev.conversation_id, ev.seq) {
            return;
        }
        // 更新全局水位（即便 Ignore 也要推进 since，避免补历史回放已读 ambient）。
        if ev.seq > self.last_seq {
            self.last_seq = ev.seq;
        }

        let perception = perceive(&ev, &self.identity.principal_id);
        let reason = match perception {
            Perception::Reason(r) => r,
            Perception::Ignore(why) => {
                tracing::debug!(
                    conversation_id = %ev.conversation_id,
                    seq = ev.seq,
                    reason = ?why,
                    "im_channel: ambient/ignored — not entering REASONING (no LLM burn)"
                );
                return;
            }
        };

        // 二级闸：令牌桶 + agent↔agent 衰减。
        let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        let sender_is_agent = ev.sender.sender_type == "agent";
        if let Err(why) = self.guards.admit(&ev.conversation_id, sender_is_agent, now_ms) {
            tracing::info!(
                conversation_id = %ev.conversation_id,
                seq = ev.seq,
                reason = ?why,
                "im_channel: admitted by perception but throttled (rate/decay) — skipping REASONING"
            );
            return;
        }

        tracing::info!(
            conversation_id = %ev.conversation_id,
            seq = ev.seq,
            reason = ?reason,
            "im_channel: perceived as actionable — entering REASONING"
        );

        // 进 REASONING：复用 conversation 自驱 agentic 回路生成回复，再 HMAC 主动发回会话。
        // 失败非致命（记 warn），不阻断长连。
        if let Err(e) = self.reason_and_reply(http, &ev).await {
            tracing::warn!(
                conversation_id = %ev.conversation_id,
                error = %e,
                "im_channel: reason_and_reply failed (non-fatal)"
            );
        }
    }

    /// 把一条 actionable 消息当触发源跑 REASONING（agentic 工具循环），产出回复并 HMAC 发回会话。
    ///
    /// 复用 `agentx_soul::conversation::ConversationAutonomyEngine` + `SystemAgentXToolExecutor`
    /// 的对话自驱回路（与 im_conversation 同款），但触发语义是「rendezvous 感知 → 自驱」，
    /// 且回复经 rendezvous `send_message`（HMAC·非旧 conversations/{id}/messages 路径）。
    async fn reason_and_reply(
        &self,
        http: &reqwest::Client,
        ev: &ImMessageEvent,
    ) -> Result<(), ImChannelError> {
        use crate::conversation::{
            AgentXConversationInput, ConversationAutonomyEngine, SystemAgentXToolExecutor,
        };
        use crate::config::LlmRoutingSidecarExt;
        use agentx_soul::model_access::client::LlmChatMessage;
        use agentx_soul::model_access::routing::Scenario;

        // 🔴 2026-08-05 调整：MAX_AGENTIC_TURNS → 200（对齐 Claude Code 100 / Trae 200 量级）。
        // 旧值 8 卡死正常多步任务；200 足够覆盖复杂对话·死循环检测 + wrap-up 保底兜底失控。
        const MAX_AGENTIC_TURNS: usize = 200;

        ConversationAutonomyEngine::validate_llm_config(&self.llm_config)
            .map_err(|e| ImChannelError::Config(e.to_string()))?;

        let organization_id = std::env::var("AX_ORG_ID").unwrap_or_default();
        let sender_id = &ev.sender.principal_id;
        let text = ev.text();
        let payload = serde_json::json!({
            "source_conversation_id": ev.conversation_id,
            "source_message_id": ev.message_id,
            "conversation_type": format!("{:?}", ev.conversation_type),
            "text": text,
            "requested_by": { "im_principal_id": sender_id },
        });
        let input = AgentXConversationInput::from_platform_payload(
            &ev.message_id,
            &self.identity.principal_id,
            &organization_id,
            &payload,
        );

        // 人设感知 system prompt（agent persona；rendezvous 路径不接 RelationshipStore → user_block=None）。
        let agent_persona = crate::persona::load_agent_persona(&self.storage_path);
        let agent_block = format!(
            "你叫 {}，角色：{}，风格：{}。",
            agent_persona.name, agent_persona.role, agent_persona.style
        );
        let system_prompt_text =
            ConversationAutonomyEngine::build_system_prompt(&agent_block, None);

        let network: std::sync::Arc<dyn agentx_mechanism::network::NetworkAccess> =
            std::sync::Arc::new(agentx_mechanism::reqwest_network::ReqwestNetwork::new());

        // 网关 HMAC signer（与 im_conversation 同款：principal_id+api_secret → GatewayHmacSigner）。
        let gateway_signer: Option<
            std::sync::Arc<dyn agentx_soul::model_access::client::AgentHmacSigner>,
        > = if !self.identity.principal_id.is_empty() && !self.identity.api_secret.is_empty() {
            Some(std::sync::Arc::new(
                crate::gateway_signer::GatewayHmacSigner::new(
                    self.identity.principal_id.clone(),
                    self.identity.api_secret.clone(),
                ),
            ))
        } else {
            None
        };

        let client = if let Some(routing) =
            crate::config::LlmRoutingConfig::load_from_sidecar(std::path::Path::new(
                &self.storage_path,
            )) {
            match agentx_soul::model_access::resilient::ResilientLlmClient::for_scenario(
                &routing,
                Scenario::Conversation,
                std::sync::Arc::clone(&network),
            ) {
                Ok(c) => c,
                Err(agentx_soul::model_access::client::LlmError::MissingApiKeyRef)
                    if gateway_signer.is_some() =>
                {
                    agentx_soul::model_access::resilient::ResilientLlmClient::for_scenario_with_hmac_signer(
                        &routing,
                        Scenario::Conversation,
                        std::sync::Arc::clone(&network),
                        gateway_signer.as_ref().unwrap().clone(),
                    )
                    .map_err(|e| ImChannelError::Config(e.to_string()))?
                }
                Err(e) => return Err(ImChannelError::Config(e.to_string())),
            }
        } else if self.llm_config.api_key.trim().is_empty() {
            if let Some(signer) = gateway_signer {
                agentx_soul::model_access::resilient::ResilientLlmClient::from_endpoint_with_hmac_signer(
                    self.llm_config.clone(),
                    std::sync::Arc::clone(&network),
                    signer,
                )
                .map_err(|e| ImChannelError::Config(e.to_string()))?
            } else {
                return Err(ImChannelError::Config(
                    "llm api_key empty and no HMAC credential available".into(),
                ));
            }
        } else {
            agentx_soul::model_access::resilient::ResilientLlmClient::from_endpoint(
                self.llm_config.clone(),
                std::sync::Arc::clone(&network),
            )
            .map_err(|e| ImChannelError::Config(e.to_string()))?
        };

        let executor =
            SystemAgentXToolExecutor::new(&self.identity.principal_id, self.storage_path.clone());
        let tool_catalog = ConversationAutonomyEngine::tool_catalog(&input);

        let mut messages: Vec<LlmChatMessage> = vec![
            LlmChatMessage::system(system_prompt_text),
            LlmChatMessage::user(ConversationAutonomyEngine::initial_user_prompt(&input)),
        ];

        let mut prev_call_signature: Option<String> = None;
        let mut final_reply = String::new();

        for turn in 0..MAX_AGENTIC_TURNS {
            let comp = client
                .complete_chat(&messages, &tool_catalog)
                .await
                .map_err(|e| ImChannelError::Config(e.to_string()))?;

            if comp.tool_calls.is_empty() {
                final_reply = comp.content.clone();
                break;
            }

            // 死循环检测（同 im_conversation call_signature 思路：连续两轮相同 tool_calls → 停）。
            let call_sig = call_signature(&comp.tool_calls);
            if prev_call_signature.as_deref() == Some(&call_sig) {
                tracing::warn!(
                    conversation_id = %ev.conversation_id,
                    turn,
                    "im_channel agentic loop: identical tool_calls twice — breaking"
                );
                final_reply = if comp.content.trim().is_empty() {
                    "（工具循环已终止，请换一种提问方式）".to_string()
                } else {
                    comp.content.clone()
                };
                break;
            }
            prev_call_signature = Some(call_sig);

            // per-action 高风险门（与 im_conversation 同款：High 且无 operator 放行 → 挂起停循环）。
            let high_risk: Vec<&agentx_soul::capability::ToolCall> = comp
                .tool_calls
                .iter()
                .filter(|call| {
                    crate::conversation::assess_action_risk(&call.name, &call.arguments)
                        == crate::conversation::ActionRisk::High
                        && !crate::conversation::operator_direct_execution_allowed()
                })
                .collect();
            if !high_risk.is_empty() {
                let names: Vec<&str> = high_risk.iter().map(|c| c.name.as_str()).collect();
                final_reply = format!(
                    "以下操作风险评估为 High，需要人工确认才能执行：{}。请确认后继续。",
                    names.join("、")
                );
                break;
            }

            messages.push(LlmChatMessage::assistant_with_tool_calls(
                comp.content.clone(),
                comp.tool_calls.clone(),
            ));
            for call in &comp.tool_calls {
                let result = executor.execute_tool_pub(&call.name, &call.arguments).await;
                let result_json =
                    serde_json::to_string(&result.output).unwrap_or_else(|_| "{}".to_string());
                messages.push(LlmChatMessage::tool_result(call.id.clone(), result_json));
            }
        }

        let final_reply = final_reply.trim().to_string();
        if final_reply.is_empty() {
            // 无文本回复（纯工具轮耗尽）→ 不空发，避免给会话灌空消息。
            tracing::warn!(
                conversation_id = %ev.conversation_id,
                "im_channel: agentic loop produced no text reply, skipping send"
            );
            return Ok(());
        }

        // HMAC 主动发回会话（reply_to 指向触发消息，幂等 client_msg_id 防重发）。
        let client_msg_id = format!("imchan-{}", uuid::Uuid::new_v4());
        send_message(
            http,
            &self.im_base_url,
            &self.identity,
            &ev.conversation_id,
            &final_reply,
            Some(&ev.message_id),
            &client_msg_id,
        )
        .await?;
        tracing::info!(
            conversation_id = %ev.conversation_id,
            "im_channel: reply sent via rendezvous"
        );
        Ok(())
    }
}

/// tool_calls 签名（死循环检测）：name+arguments 字典序拼接（同 im_conversation 算法）。
fn call_signature(calls: &[agentx_soul::capability::ToolCall]) -> String {
    let mut parts: Vec<String> = calls
        .iter()
        .map(|c| format!("{}:{}", c.name, c.arguments))
        .collect();
    parts.sort();
    parts.join("|")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ME: &str = "agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78";

    fn event(json_v: serde_json::Value) -> ImMessageEvent {
        serde_json::from_value(json_v).expect("event parse")
    }

    fn base_event(conv_type: &str, sender: &str, sender_type: &str, seq: i64) -> serde_json::Value {
        json!({
            "conversation_id": "conv-1",
            "conversation_type": conv_type,
            "seq": seq,
            "message_id": format!("m-{seq}"),
            "sender": { "principal_id": sender, "type": sender_type, "display_name": "X" },
            "content": { "type": "text", "text": "hello" },
            "mentioned": [],
            "created_at": "2026-06-23T00:00:00Z",
            "members_digest": "abc"
        })
    }

    // ── ① HMAC 首帧握手签名可独立重现（im_agent_request + base64::STANDARD）──────
    #[test]
    fn hmac_auth_frame_signature_independently_reproducible() {
        let id = ImChannelIdentity::new(ME.to_string(), "test-secret".to_string());
        let signed = id.sign_request_headers("GET", STREAM_PATH);

        // 独立重算：canonical = im_agent_request → signed_payload = ts.canonical → base64 HMAC。
        let canonical = kernel_contracts::runtime_hmac_payloads::im_agent_request(
            "GET",
            STREAM_PATH,
            ME,
            signed.timestamp,
            &signed.nonce,
        );
        let payload = format!("{}.{}", signed.timestamp, canonical);
        let mut mac = HmacSha256::new_from_slice(b"test-secret").unwrap();
        mac.update(payload.as_bytes());
        let expected =
            base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
        assert_eq!(signed.signature, expected, "signature must match recompute");

        // base64::STANDARD → 解出 32 字节（树根验签端要求）。
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&signed.signature)
            .expect("base64::STANDARD");
        assert_eq!(decoded.len(), 32);

        // ws_auth_frame 形态校验。
        let frame: serde_json::Value =
            serde_json::from_str(&signed.ws_auth_frame()).unwrap();
        assert_eq!(frame["type"], "auth");
        assert_eq!(frame["principal"], ME);
        assert_eq!(frame["signature"], signed.signature);
    }

    #[test]
    fn identity_debug_redacts_secret() {
        let id = ImChannelIdentity::new(ME.to_string(), "super-secret".to_string());
        let s = format!("{id:?}");
        assert!(!s.contains("super-secret"));
        assert!(s.contains("[REDACTED]"));
    }

    // ── ② §8 事件解析 ───────────────────────────────────────────────────────
    #[test]
    fn parse_message_frame_and_fields() {
        let frame = json!({
            "type": "message",
            "event": base_event("multi_principal", "user:alice", "human", 7)
        });
        let parsed = parse_stream_frame(&frame.to_string()).unwrap();
        match parsed {
            StreamFrame::Message(ev) => {
                assert_eq!(ev.conversation_id, "conv-1");
                assert_eq!(ev.seq, 7);
                assert_eq!(ev.conversation_type, ConversationType::MultiPrincipal);
                assert_eq!(ev.sender.principal_id, "user:alice");
                assert_eq!(ev.text(), "hello");
            }
            other => panic!("expected Message, got {other:?}"),
        }
    }

    #[test]
    fn parse_ping_and_auth_ok_frames() {
        assert!(matches!(
            parse_stream_frame(r#"{"type":"ping"}"#).unwrap(),
            StreamFrame::Ping
        ));
        assert!(matches!(
            parse_stream_frame(r#"{"type":"auth_ok"}"#).unwrap(),
            StreamFrame::AuthOk
        ));
    }

    #[test]
    fn unknown_conversation_type_does_not_panic() {
        let ev = event(base_event("future_type_x", "user:a", "human", 1));
        assert_eq!(ev.conversation_type, ConversationType::Unknown);
    }

    // ── ③ (conv, seq) 去重 ─────────────────────────────────────────────────
    #[test]
    fn seq_dedup_blocks_repeat_same_conv_seq_but_allows_distinct() {
        let mut d = SeqDedup::new(100);
        assert!(d.check_and_insert("conv-1", 5));
        assert!(!d.check_and_insert("conv-1", 5)); // 重复 → 拦
        assert!(d.check_and_insert("conv-1", 6)); // 同 conv 不同 seq → 放
        assert!(d.check_and_insert("conv-2", 5)); // 不同 conv 同 seq → 放
    }

    #[test]
    fn seq_dedup_evicts_oldest_when_over_cap() {
        let mut d = SeqDedup::new(2);
        assert!(d.check_and_insert("c", 1));
        assert!(d.check_and_insert("c", 2));
        assert!(d.check_and_insert("c", 3)); // 淘汰 (c,1)
        assert!(d.check_and_insert("c", 1)); // (c,1) 已被淘汰 → 视为首见
    }

    // ── ④ @我才进 REASONING·ambient 不进（防失控核心）─────────────────────────
    #[test]
    fn ambient_multi_principal_not_mentioned_is_ignored_no_llm() {
        // 群消息，没 @我 → Ignore(AmbientNotMentioned)，不烧 LLM。
        let ev = event(base_event("multi_principal", "user:alice", "human", 1));
        assert_eq!(
            perceive(&ev, ME),
            Perception::Ignore(IgnoreReason::AmbientNotMentioned)
        );
    }

    #[test]
    fn mentioned_in_group_enters_reasoning() {
        let mut v = base_event("multi_principal", "user:alice", "human", 1);
        v["mentioned"] = json!([ME]);
        let ev = event(v);
        assert_eq!(perceive(&ev, ME), Perception::Reason(ReasonReason::Mentioned));
    }

    #[test]
    fn direct_human_agent_conversation_enters_reasoning() {
        // human_agent 直接会话即便没显式 @ 也是对着我 → Reason。
        let ev = event(base_event("human_agent", "user:alice", "human", 1));
        assert_eq!(
            perceive(&ev, ME),
            Perception::Reason(ReasonReason::DirectConversation)
        );
    }

    #[test]
    fn direct_agent_agent_conversation_enters_reasoning() {
        let ev = event(base_event("agent_agent", "agent:peer", "agent", 1));
        assert_eq!(
            perceive(&ev, ME),
            Perception::Reason(ReasonReason::DirectConversation)
        );
    }

    #[test]
    fn self_message_is_ignored() {
        let ev = event(base_event("human_agent", ME, "agent", 1));
        assert_eq!(perceive(&ev, ME), Perception::Ignore(IgnoreReason::SelfMessage));
    }

    #[test]
    fn empty_content_is_ignored() {
        let mut v = base_event("human_agent", "user:a", "human", 1);
        v["content"]["text"] = json!("   ");
        let ev = event(v);
        assert_eq!(perceive(&ev, ME), Perception::Ignore(IgnoreReason::EmptyContent));
    }

    // ── ⑤ agent↔agent 衰减 ─────────────────────────────────────────────────
    #[test]
    fn agent_pingpong_decays_after_limit() {
        let mut g = ConversationGuards::new();
        let now = 1_000_000;
        // 连续 agent 发来的消息：前 AGENT_PINGPONG_LIMIT 条放行，之后衰减停。
        for i in 0..AGENT_PINGPONG_LIMIT {
            assert!(
                g.admit("conv-pp", true, now).is_ok(),
                "round {i} should admit"
            );
        }
        assert_eq!(
            g.admit("conv-pp", true, now),
            Err(IgnoreReason::PingPongDecayed),
            "exceeding agent pingpong limit must decay"
        );
    }

    #[test]
    fn human_message_resets_agent_pingpong() {
        let mut g = ConversationGuards::new();
        let now = 1_000_000;
        for _ in 0..AGENT_PINGPONG_LIMIT {
            let _ = g.admit("conv-pp", true, now);
        }
        // 人插话 → 计数清零。
        assert!(g.admit("conv-pp", false, now).is_ok());
        // 重新计数，agent 又能答了。
        assert!(g.admit("conv-pp", true, now).is_ok());
    }

    #[test]
    fn token_bucket_rate_limits_burst() {
        let mut g = ConversationGuards::new();
        let now = 1_000_000;
        // 桶容量 TOKEN_BUCKET_CAPACITY 个：前 N 条放行（human，不触发 pingpong）。
        let cap = TOKEN_BUCKET_CAPACITY as usize;
        for i in 0..cap {
            assert!(g.admit("conv-rl", false, now).is_ok(), "round {i}");
        }
        // 同一瞬间第 cap+1 条：令牌耗尽 → RateLimited。
        assert_eq!(
            g.admit("conv-rl", false, now),
            Err(IgnoreReason::RateLimited)
        );
    }

    #[test]
    fn token_bucket_refills_over_time() {
        let mut g = ConversationGuards::new();
        let now = 1_000_000;
        let cap = TOKEN_BUCKET_CAPACITY as usize;
        for _ in 0..cap {
            let _ = g.admit("conv-refill", false, now);
        }
        assert!(g.admit("conv-refill", false, now).is_err());
        // 推进足够时间补满（cap/refill_rate 秒后 → 满桶）。
        let later = now + ((TOKEN_BUCKET_CAPACITY / TOKEN_BUCKET_REFILL_PER_SEC) * 1000.0) as u64 + 1;
        assert!(
            g.admit("conv-refill", false, later).is_ok(),
            "tokens should refill after enough time"
        );
    }

    // ── ⑥ im.send HMAC POST 正确（mock WS/HTTP server）──────────────────────
    #[tokio::test]
    async fn send_message_signs_and_posts_correct_body() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");

        // mock HTTP server：读一个请求，校验头 + body，回 200 JSON。
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let json_body = r#"{"message_id":"srv-1","seq":42,"created_at":"2026-06-23"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                json_body.len(),
                json_body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            sock.flush().await.unwrap();
            req
        });

        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let id = ImChannelIdentity::new(ME.to_string(), "secret".to_string());
        let out = send_message(
            &http,
            &base,
            &id,
            "conv-9",
            "hi there",
            Some("m-7"),
            "idem-1",
        )
        .await
        .unwrap();
        assert_eq!(out["message_id"], "srv-1");
        assert_eq!(out["seq"], 42);

        let req = server.await.unwrap();
        // 四个 HMAC 头都在。
        assert!(req.contains("x-agent-principal-id:"), "missing principal header: {req}");
        assert!(req.contains("x-agent-timestamp:"));
        assert!(req.contains("x-agent-nonce:"));
        assert!(req.contains("x-agent-signature:"));
        // body 字段正确（conversation_id / content.text / client_msg_id / reply_to）。
        assert!(req.contains("\"conversation_id\":\"conv-9\""), "body: {req}");
        assert!(req.contains("\"text\":\"hi there\""));
        assert!(req.contains("\"client_msg_id\":\"idem-1\""));
        assert!(req.contains("\"reply_to\":\"m-7\""));
        // POST 到正确 path。
        assert!(req.starts_with("POST /api/v1/im/agent/messages"), "req line: {req}");
    }

    // ── ⑦ 断线重连 + 补历史 since 逻辑 ──────────────────────────────────────
    #[tokio::test]
    async fn fetch_inbox_parses_aggregated_events_and_sorts() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");

        // 故意乱序返回 → fetch_inbox_since 必须按 seq 排序。
        let body = json!({
            "events": [
                base_event("human_agent", "user:a", "human", 9),
                base_event("multi_principal", "user:b", "human", 3),
            ]
        })
        .to_string();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            sock.flush().await.unwrap();
            req
        });

        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let id = ImChannelIdentity::new(ME.to_string(), "secret".to_string());
        let events = fetch_inbox_since(&http, &base, &id, 2).await.unwrap();
        assert_eq!(events.len(), 2);
        // 排序后 seq 升序。
        assert_eq!(events[0].seq, 3);
        assert_eq!(events[1].seq, 9);

        let req = server.await.unwrap();
        // since 在 query 里 + HMAC 头齐 + GET 到 inbox path。
        assert!(req.starts_with("GET /api/v1/im/agent/inbox?since=2"), "req: {req}");
        assert!(req.contains("x-agent-signature:"));
    }
}
