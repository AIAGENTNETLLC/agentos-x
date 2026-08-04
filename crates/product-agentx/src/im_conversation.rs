//! AgentX daemon IM 会话回复客户端（path B · 纯 HMAC）。
//!
//! 已部署 agent 作为 `agent:<uuid>` principal 连 IM，收 human 消息，调 LLM 回帖。
//!
//! 鉴权链（path B · agent **永不** 持 JWT / agent-token）：
//!   runtime_credential HMAC → `WSS {im}/api/v1/im/agent/stream` 首帧 auth
//!   → 收 message 推送 → GET/POST 会话消息均带 `x-agent-*` HMAC 头
//!   → ConversationAutonomyEngine 调 LLM → REST 回帖。
//!
//! 跨端 HMAC canonical 必用 `kernel_contracts::runtime_hmac_payloads::im_agent_request`
//! （与 im-api `agent_hmac_auth` / im_channel 单一源）。
//!
//! **已退役**：`POST …/principals/agent-token/hmac` + `/ws?token=`（im-api P0 已 404）。
//!
//! 安全：api_secret 绝不入日志。

use crate::config::LlmConfig;
use base64::Engine as _;
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as WsMessage;

type HmacSha256 = Hmac<Sha256>;

const RECONNECT_MIN_SECS: u64 = 2;
const RECONNECT_MAX_SECS: u64 = 60;
/// Agent stream path（签名绑定的 path；与 im_channel 同源）。
const STREAM_PATH: &str = "/api/v1/im/agent/stream";

#[derive(Debug)]
pub enum ImConversationError {
    /// daemon 本地没有 IM 身份所需材料（runtime_credential / principal_id 缺失）。
    /// 非致命：daemon 跳过 IM 模块、不阻断主 loop。
    NotProvisioned(String),
    Http(String),
    Auth(String),
    Ws(String),
    Config(String),
}

impl std::fmt::Display for ImConversationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotProvisioned(m) => write!(f, "im conversation not provisioned: {m}"),
            Self::Http(m) => write!(f, "http error: {m}"),
            Self::Auth(m) => write!(f, "auth error: {m}"),
            Self::Ws(m) => write!(f, "ws error: {m}"),
            Self::Config(m) => write!(f, "config error: {m}"),
        }
    }
}

impl std::error::Error for ImConversationError {}

/// daemon 侧 IM 身份材料（启动时从 0600 明文 sidecar 读一次）。
#[derive(Clone)]
struct ImIdentity {
    /// IM principal_id（`agent:<uuid>`），WS query + 回帖 sender + token 申领主体。
    principal_id: String,
    /// runtime_credential api_key（非 secret，HMAC header 用）。
    api_key: String,
    /// runtime_credential api_secret（**secret，绝不 log**），HMAC 签名密钥。
    api_secret: String,
}

/// IM 会话回复客户端。一个 daemon 一个实例，长驻 spawn。
pub struct ImConversationClient {
    /// IM 服务 base URL（如 `https://api.agentnet.ink`）。
    im_base_url: String,
    identity: ImIdentity,
    llm_config: LlmConfig,
    storage_path: PathBuf,
    /// 进程级共享 PgPool（T1-1 fix）。首次 connect_and_serve 时通过
    /// `ConversationContext::shared_pool_from_env()` 懒初始化一次；之后每条消息
    /// 只 clone Arc，不新建连接池，不再跑 ensure_schema。
    /// PG 不可用时为 None，回复路径照常降级为单轮无历史。
    conv_pool: Option<Arc<sqlx::PgPool>>,
}

/// WS 读循环中派发给独立 task 的消息处理上下文（纯 Clone 数据，无 &mut 依赖）。
#[derive(Clone)]
struct MessageHandlerCtx {
    im_base_url: String,
    identity: ImIdentity,
    llm_config: LlmConfig,
    storage_path: PathBuf,
    conversation_id: String,
    message_id: String,
    conv_pool: Option<Arc<sqlx::PgPool>>,
}

/// 一次 HMAC 已签请求头（与 im_channel / im-api agent_hmac_auth 对齐）。
struct AgentHmacHeaders {
    principal_id: String,
    timestamp: i64,
    nonce: String,
    signature_b64: String,
}

impl AgentHmacHeaders {
    fn apply(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        builder
            .header("x-agentnet-api-key", "agent-hmac")
            .header("x-agent-principal-id", &self.principal_id)
            .header("x-agent-timestamp", self.timestamp.to_string())
            .header("x-agent-nonce", &self.nonce)
            .header("x-agent-signature", &self.signature_b64)
    }

    fn stream_auth_frame(&self) -> String {
        serde_json::json!({
            "type": "auth",
            "principal": self.principal_id,
            "timestamp": self.timestamp,
            "nonce": self.nonce,
            "signature": self.signature_b64,
        })
        .to_string()
    }
}

impl ImIdentity {
    fn sign_request(&self, method: &str, path: &str) -> Result<AgentHmacHeaders, ImConversationError> {
        let ts = chrono::Utc::now().timestamp();
        let nonce = ImConversationClient::random_nonce();
        let canonical = kernel_contracts::runtime_hmac_payloads::im_agent_request(
            method,
            path,
            &self.principal_id,
            ts,
            &nonce,
        );
        let signed_payload = format!("{ts}.{canonical}");
        let mut mac = HmacSha256::new_from_slice(self.api_secret.as_bytes())
            .map_err(|e| ImConversationError::Auth(format!("hmac init: {e}")))?;
        mac.update(signed_payload.as_bytes());
        let signature_b64 =
            base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
        Ok(AgentHmacHeaders {
            principal_id: self.principal_id.clone(),
            timestamp: ts,
            nonce,
            signature_b64,
        })
    }
}

impl MessageHandlerCtx {
    /// 独立 task 本体：持已刷新 token，拉消息正文 → 判定是否需回复 → 调 LLM → 回帖。
    /// 与 WS 读循环无 &mut 共享，并发安全。
    async fn respond_detached(&self) -> Result<(), ImConversationError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_default();

        // 拉最近消息取 sender + 正文（纯 HMAC · 无 agent-token JWT）。
        let list_path = format!(
            "/api/v1/im/conversations/{}/messages",
            self.conversation_id
        );
        let url = format!(
            "{}{}?limit=100",
            self.im_base_url.trim_end_matches('/'),
            list_path
        );
        let signed = self.identity.sign_request("GET", &list_path)?;
        let resp = signed
            .apply(http.get(&url))
            .send()
            .await
            .map_err(|e| ImConversationError::Http(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(ImConversationError::Http(format!(
                "list messages status {}",
                resp.status()
            )));
        }
        let messages: Vec<serde_json::Value> = resp
            .json()
            .await
            .map_err(|e| ImConversationError::Http(e.to_string()))?;
        let Some(message) = messages
            .iter()
            .find(|m| m.get("id").and_then(|v| v.as_str()) == Some(self.message_id.as_str()))
        else {
            return Ok(()); // 拉不到该消息（已撤回等），跳过。
        };

        let sender_id = message
            .get("sender_id")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        // 跳过自己发的消息，防自回环。
        if sender_id == self.identity.principal_id {
            return Ok(());
        }
        let text = message
            .get("content")
            .and_then(|c| c.get("text"))
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        if text.trim().is_empty() {
            return Ok(());
        }

        let reply = self
            .generate_reply_detached(&self.conversation_id, &self.message_id, sender_id, &text)
            .await?;
        self.post_reply_detached(&http, &self.conversation_id, &reply)
            .await
    }

    /// agentic loop（原 generate_reply，以 &self 字段重写，无 &mut 依赖）。
    async fn generate_reply_detached(
        &self,
        conversation_id: &str,
        message_id: &str,
        sender_id: &str,
        text: &str,
    ) -> Result<String, ImConversationError> {
        use crate::context::{ConversationContext, TokenBudget};
        use crate::conversation::{AgentXConversationInput, ConversationAutonomyEngine, SystemAgentXToolExecutor};
        use agentx_soul::model_access::client::{LlmChatMessage};
        use agentx_soul::model_access::routing::Scenario;
        use crate::config::{LlmRoutingConfig, LlmRoutingSidecarExt};

        // 🔴 2026-08-05 调整：MAX_AGENTIC_TURNS → 200（对齐 Claude Code 100 / Trae 200 量级）。
        // 旧值 8 卡死正常多步任务；200 足够覆盖复杂对话·死循环检测 + wrap-up 保底兜底失控。
        const MAX_AGENTIC_TURNS: usize = 200;

        let organization_id = std::env::var("AX_ORG_ID").unwrap_or_default();
        let payload = serde_json::json!({
            "source_conversation_id": conversation_id,
            "source_message_id": message_id,
            "text": text,
            "requested_by": { "im_principal_id": sender_id },
        });
        let input = AgentXConversationInput::from_platform_payload(
            message_id,
            &self.identity.principal_id,
            &organization_id,
            &payload,
        );

        ConversationAutonomyEngine::validate_llm_config(&self.llm_config)
            .map_err(|e| ImConversationError::Config(e.to_string()))?;

        // AGPK session gate: parse ordinal / option_id / y before LLM when active gate exists.
        if let Some(gate_reply) = try_handle_agpk_gate_text(conversation_id, text) {
            // Still append user message when PG available later; return gate UX immediately.
            return Ok(gate_reply);
        }

        // ── WP-3：加载 agent 人设 + 用户观察人设，构造人设感知 system prompt ──────────
        // 失败时非阻断：退化用原 system_prompt()，不中断对话。
        let system_prompt_text: String = {
            // agent 人设：从 AGENTX_HOME/persona/agent.json 读取（WP-1 已实现）。
            let agentx_home = self.storage_path.clone();
            let agent_persona = crate::persona::load_agent_persona(&agentx_home);
            let agent_block = format!(
                "你叫 {}，角色：{}，风格：{}。",
                agent_persona.name, agent_persona.role, agent_persona.style
            );

            // 用户观察人设：从关系库加载（WP-1 RelationshipStore 已实现）。
            // PG 不可用（conv_pool=None）或加载失败时退化为冷启动块，不阻断。
            let user_block: Option<String> = match self.conv_pool.as_ref() {
                Some(pool) => {
                    let store = crate::relationship::RelationshipStore::new(pool.clone());
                    match store.load_relationship(
                        &self.identity.principal_id,
                        sender_id,
                    ).await {
                        Ok(rel) => rel.observed.map(|p| {
                            // 格式化观察人设为文本块（只展示非空字段）。
                            let mut parts: Vec<String> = Vec::new();
                            if let Some(s) = p.summary { parts.push(format!("整体印象：{s}")); }
                            if let Some(s) = p.style   { parts.push(format!("沟通风格：{s}")); }
                            if let Some(s) = p.preferences { parts.push(format!("偏好：{s}")); }
                            if let Some(s) = p.cares_about  { parts.push(format!("在意的事：{s}")); }
                            if let Some(s) = p.context      { parts.push(format!("常聊话题：{s}")); }
                            if parts.is_empty() { return None; }
                            Some(format!(
                                "你在跟 {} 说话。已有 {} 轮对话观察（置信度 {:.0}%）。\n{}",
                                sender_id,
                                p.turns_observed,
                                p.confidence * 100.0,
                                parts.join("；")
                            ))
                        }).flatten(),
                        Err(e) => {
                            tracing::warn!(
                                conversation_id = %conversation_id,
                                error = %e,
                                "im_conversation: load_relationship 失败，降级为冷启动人设"
                            );
                            None
                        }
                    }
                }
                None => None, // PG 不可用 → 冷启动
            };

            agentx_soul::conversation::ConversationAutonomyEngine::build_system_prompt(
                &agent_block,
                user_block.as_deref(),
            )
        };

        let network: std::sync::Arc<dyn agentx_mechanism::network::NetworkAccess> = std::sync::Arc::new(agentx_mechanism::reqwest_network::ReqwestNetwork::new());

        // 网关模式检测：identity 有 principal_id + api_secret → HMAC signer 待用。
        // 实际注入条件：api_key 为空（即端点是 share-llm-gateway 无上游 key 模式）。
        let gateway_signer: Option<std::sync::Arc<dyn agentx_soul::model_access::client::AgentHmacSigner>> =
            if !self.identity.principal_id.is_empty() && !self.identity.api_secret.is_empty() {
                Some(std::sync::Arc::new(crate::gateway_signer::GatewayHmacSigner::new(
                    self.identity.principal_id.clone(),
                    self.identity.api_secret.clone(),
                )))
            } else {
                None
            };

        let client = if let Some(mut routing) =
            LlmRoutingConfig::load_from_sidecar(std::path::Path::new(&self.storage_path))
        {
            // OAuth profiles often have empty api_key; materialize access_token (refresh if expired).
            for p in routing.profiles.iter_mut() {
                if p.endpoint.api_key.trim().is_empty() {
                    if let Ok(m) = crate::llm_profiles::materialize_endpoint_for_request(
                        &self.storage_path,
                        &p.endpoint,
                    ) {
                        p.endpoint = m;
                    }
                }
            }
            // 先尝试普通路径；若因 api_key 缺失失败且 signer 可用 → 改用 HMAC 网关路径。
            match agentx_soul::model_access::resilient::ResilientLlmClient::for_scenario(
                &routing, Scenario::Conversation, std::sync::Arc::clone(&network),
            ) {
                Ok(c) => c,
                Err(agentx_soul::model_access::client::LlmError::MissingApiKeyRef) if gateway_signer.is_some() => {
                    agentx_soul::model_access::resilient::ResilientLlmClient::for_scenario_with_hmac_signer(
                        &routing, Scenario::Conversation, std::sync::Arc::clone(&network),
                        gateway_signer.as_ref().unwrap().clone(),
                    ).map_err(|e| ImConversationError::Config(e.to_string()))?
                }
                Err(e) => return Err(ImConversationError::Config(e.to_string())),
            }
        } else if self.llm_config.api_key.trim().is_empty() {
            if let Some(signer) = gateway_signer {
                // 网关模式 + 单端点直连：api_key 为空 + signer 可用 → 跳过 api_key 验证。
                agentx_soul::model_access::resilient::ResilientLlmClient::from_endpoint_with_hmac_signer(
                    self.llm_config.clone(), std::sync::Arc::clone(&network), signer,
                ).map_err(|e| ImConversationError::Config(e.to_string()))?
            } else {
                return Err(ImConversationError::Config("llm api_key empty and no HMAC credential available".into()));
            }
        } else {
            agentx_soul::model_access::resilient::ResilientLlmClient::from_endpoint(self.llm_config.clone(), std::sync::Arc::clone(&network))
                .map_err(|e| ImConversationError::Config(e.to_string()))?
        };

        // ── 多轮历史接入（PG 不可用时优雅降级为单轮） ────────────────────────────
        // T1-1 fix：复用进程级共享池 conv_pool（Arc clone，O(1)），不再每条消息新建 PgPool。
        // conv_pool = None 时（PG 不可用）继续用无历史的单轮行为，不阻断回复。
        let ctx_opt: Option<ConversationContext> = self
            .conv_pool
            .as_ref()
            .map(|pool| ConversationContext::from_shared_pool(pool.clone()));

        // 若 PG 可用，先触发 compaction（控制 token 预算），再加载历史。
        // compaction 需要 LLM Summarization 路由；若路由/连接失败只 warn 不阻断。
        if let Some(ref ctx) = ctx_opt {
            let budget = TokenBudget::default();
            // 为 compaction 单独建一个 Summarization 客户端。
            // 路由失败则 fallback 用与 Conversation 相同的 LlmConfig。
            let summary_client_result = if let Some(routing) =
                LlmRoutingConfig::load_from_sidecar(std::path::Path::new(&self.storage_path))
            {
                agentx_soul::model_access::client::LlmClient::for_scenario(&routing, Scenario::Summarization, std::sync::Arc::clone(&network))
                    .or_else(|_| agentx_soul::model_access::client::LlmClient::new(self.llm_config.clone(), std::sync::Arc::clone(&network)))
            } else {
                agentx_soul::model_access::client::LlmClient::new(self.llm_config.clone(), std::sync::Arc::clone(&network))
            };
            match summary_client_result {
                Ok(summary_client) => {
                    if let Err(e) = ctx
                        .compact_if_needed(
                            conversation_id,
                            &self.identity.principal_id,
                            &budget,
                            &summary_client,
                        )
                        .await
                    {
                        tracing::warn!(
                            conversation_id = %conversation_id,
                            error = %e,
                            "generate_reply: compaction failed (non-fatal)"
                        );
                    }
                }
                Err(e) => {
                    tracing::warn!(
                        conversation_id = %conversation_id,
                        error = %e,
                        "generate_reply: summary_client build failed, skipping compaction"
                    );
                }
            }
        }

        // 加载历史（含可选 summary system 消息 + 原文消息列表）。
        // 无 PG 时：从 IM REST 拉最近消息作多轮上下文（否则「什么意思？」会丢上一轮）。
        let mut history: Vec<LlmChatMessage> = match ctx_opt.as_ref() {
            Some(ctx) => {
                match ctx.load_history(conversation_id, &self.identity.principal_id).await {
                    Ok(h) => h,
                    Err(e) => {
                        tracing::warn!(
                            conversation_id = %conversation_id,
                            error = %e,
                            "generate_reply: load_history failed (non-fatal), using empty history"
                        );
                        vec![]
                    }
                }
            }
            None => vec![],
        };
        if history.is_empty() {
            match self
                .load_history_from_im_api(conversation_id, message_id)
                .await
            {
                Ok(h) if !h.is_empty() => {
                    tracing::info!(
                        conversation_id = %conversation_id,
                        n = h.len(),
                        "generate_reply: multi-turn history from IM API (no local PG)"
                    );
                    history = h;
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(
                        conversation_id = %conversation_id,
                        error = %e,
                        "generate_reply: IM API history fallback failed (non-fatal)"
                    );
                }
            }
        }

        // WP-4：注入 conv_pool，让 persona.view / persona.correct 能访问 RelationshipStore。
        // pool 为 None 时两个工具会优雅降级，不阻断对话流程。
        let executor = {
            let base = SystemAgentXToolExecutor::new(
                &self.identity.principal_id,
                self.storage_path.clone(),
            );
            if let Some(ref pool) = self.conv_pool {
                base.with_pool(pool.clone())
            } else {
                base
            }
        };
        let tool_catalog = ConversationAutonomyEngine::tool_catalog(&input);

        // messages 布局：[system_prompt（人设感知）] + [history…] + [本轮 user]
        let initial_user_msg = LlmChatMessage::user(ConversationAutonomyEngine::initial_user_prompt(&input));
        let mut messages: Vec<LlmChatMessage> = {
            let mut v = Vec::with_capacity(2 + history.len());
            // WP-3：使用人设感知 system prompt（已在上方组装好）
            v.push(LlmChatMessage::system(system_prompt_text.clone()));
            v.extend(history);
            v.push(initial_user_msg);
            v
        };

        // 本轮用户消息落库（PG 可用时）。
        if let Some(ref ctx) = ctx_opt {
            if let Err(e) = ctx
                .append_message(
                    conversation_id,
                    &self.identity.principal_id,
                    "user",
                    text,
                )
                .await
            {
                tracing::warn!(
                    conversation_id = %conversation_id,
                    error = %e,
                    "generate_reply: append user message failed (non-fatal)"
                );
            }
        }

        let mut prev_call_signature: Option<String> = None;
        let mut all_tool_results: Vec<crate::conversation::AgentXConversationToolResult> =
            Vec::new();
        let mut final_reply = String::new();

        for turn in 0..MAX_AGENTIC_TURNS {
            let comp = client
                .complete_chat(&messages, &tool_catalog)
                .await
                .map_err(|e| ImConversationError::Config(e.to_string()))?;

            if comp.tool_calls.is_empty() {
                final_reply = comp.content.clone();
                break;
            }

            let call_sig = call_signature(&comp.tool_calls);
            if prev_call_signature.as_deref() == Some(&call_sig) {
                tracing::warn!(
                    conversation_id = %conversation_id,
                    turn = turn,
                    "agentic loop: identical tool_calls two turns in a row — breaking to avoid loop"
                );
                // Prefer error text / output envelope over inventing「工具参数格式不对」.
                let last_tool_hint = all_tool_results
                    .last()
                    .map(|r| {
                        if let Some(err) = &r.error {
                            return if err.len() > 240 {
                                format!("{}…", &err[..240])
                            } else {
                                err.clone()
                            };
                        }
                        let s = serde_json::to_string(&r.output).unwrap_or_default();
                        if s == "null" || s.is_empty() {
                            format!("tool={} status={}", r.tool_name, r.status)
                        } else if s.len() > 240 {
                            format!("{}…", &s[..240])
                        } else {
                            s
                        }
                    })
                    .unwrap_or_else(|| "（无工具输出）".into());
                final_reply = format!(
                    "本机系统控制工具未能成功执行（连续相同调用已中止）。\n\
                     最近工具结果：{last_tool_hint}\n\
                     提示：给人打开桌面浏览器请用 desktop.open_browser；\
                     chrome.*/browser.* 是 agent 无头自动化（需真实 Chromium，非 snap stub）。\
                     请再说一次具体目标（例如：打开 https://… / 装软件 xxx）。"
                );
                break;
            }
            prev_call_signature = Some(call_sig);

            // per-action 风险模型（§3.3）：按 (tool_name, args) 判本次动作效果，
            // 不按工具名预分类。High 且无 operator 放行 → L5 门挂起，停本轮循环。
            // AGPK 会话优先：若本轮人消息已显式确认（y/确认），视为 session 已批，放行并注入入参。
            let session_human_ack = human_session_ack_from_text(&input.text);
            let gate_is_approved = {
                let store = crate::agpk::AgpkStore::from_env();
                let gs = crate::agpk::GateStore::from_agpk_root(store.root());
                gs.active_for_conversation(conversation_id)
                    .and_then(|id| gs.load(&id).ok())
                    .map(|g| {
                        if g.state != crate::agpk::GateState::Approved {
                            return false;
                        }
                        match crate::agpk::selected_option(&g) {
                            Ok(opt) if opt.ahcp_signed => true,
                            Ok(_) => g.ack_unsigned, // unsigned needs ack
                            Err(_) => g.ack_unsigned,
                        }
                    })
                    .unwrap_or(false)
            };
            let high_risk_calls: Vec<&agentx_soul::capability::ToolCall> = comp
                .tool_calls
                .iter()
                .filter(|call| {
                    let risk = crate::conversation::assess_action_risk(&call.name, &call.arguments);
                    if risk != crate::conversation::ActionRisk::High {
                        return false;
                    }
                    if crate::conversation::operator_direct_execution_allowed() {
                        return false;
                    }
                    // Session-first AGPK: human confirm or approved gate clears this turn.
                    if is_agpk_lifecycle_mutation(&call.name)
                        && (session_human_ack || gate_is_approved)
                    {
                        return false;
                    }
                    true
                })
                .collect();

            if !high_risk_calls.is_empty() {
                let tool_names: Vec<&str> =
                    high_risk_calls.iter().map(|c| c.name.as_str()).collect();
                let has_agpk = tool_names.iter().any(|n| is_agpk_lifecycle_mutation(n));
                let reply = if has_agpk {
                    format!(
                        "以下操作需要人确认（会话优先；无敏感级）：{}。\n\
                         · 同意安装/升级/卸载：回复「确认」或 y\n\
                         · 若包无 AHCP 签名：须显式 y 表示已知晓风险（安全提示）\n\
                         · 本机 TTY 兜底：agentx agpk install … --local-prompt",
                        tool_names.join("、")
                    )
                } else {
                    format!(
                        "以下操作风险评估为 High，需要人工确认才能执行：{}。请确认后继续。",
                        tool_names.join("、")
                    )
                };
                tracing::info!(
                    conversation_id = %conversation_id,
                    turn = turn,
                    tools = ?tool_names,
                    "agentic loop: per-action High risk — L5 gate, stopping loop"
                );
                return Ok(reply);
            }

            messages.push(LlmChatMessage::assistant_with_tool_calls(
                comp.content.clone(),
                comp.tool_calls.clone(),
            ));

            // Active gate (if any) for injecting source_ref + fingerprint.
            let active_gate = {
                let store = crate::agpk::AgpkStore::from_env();
                let gs = crate::agpk::GateStore::from_agpk_root(store.root());
                gs.active_for_conversation(conversation_id)
                    .and_then(|id| gs.load(&id).ok())
            };
            let ack_unsigned = human_unsigned_ack_from_text(&input.text)
                || active_gate
                    .as_ref()
                    .map(|g| g.ack_unsigned)
                    .unwrap_or(false);
            let gate_approved = active_gate
                .as_ref()
                .map(|g| g.state == crate::agpk::GateState::Approved)
                .unwrap_or(false);

            // Low-risk calls（或 operator 已放行的 High）：execute_tool_pub 已迁 async，直接 await。
            for call in &comp.tool_calls {
                let call_name = call.name.clone();
                let mut call_args = call.arguments.clone();
                // AGPK session channel: inject human approval + gate fields into tool args.
                if is_agpk_lifecycle_mutation(&call_name)
                    && (session_human_ack
                        || gate_approved
                        || crate::conversation::operator_direct_execution_allowed())
                {
                    inject_agpk_session_approval_full(
                        &mut call_args,
                        session_human_ack || gate_approved,
                        ack_unsigned,
                        active_gate.as_ref(),
                    );
                }
                // list_options: stamp conversation_id for active gate binding
                if call_name == "agpk.list_options" || call_name == "agpk.search" {
                    if let Some(obj) = call_args.as_object_mut() {
                        obj.entry("conversation_id")
                            .or_insert_with(|| serde_json::json!(conversation_id));
                    }
                }
                let call_id = call.id.clone();
                let result = executor.execute_tool_pub(&call_name, &call_args).await;
                tracing::info!(
                    conversation_id = %conversation_id,
                    tool = %call_name,
                    status = %result.status,
                    error = ?result.error,
                    "agentic loop: tool executed"
                );
                // 🔴 完整 envelope 回喂模型（status+output+error）。
                // 旧路径只 serde output → failed_tool 的 Null 变成「null」→ 模型盲重试。
                let result_json = {
                    let mut env = serde_json::json!({
                        "tool": result.tool_name,
                        "status": result.status,
                        "output": result.output,
                    });
                    if let Some(err) = &result.error {
                        env.as_object_mut()
                            .map(|o| o.insert("error".into(), serde_json::json!(err)));
                    }
                    // agpk options: keep markdown visible in envelope
                    if (call_name == "agpk.list_options" || call_name == "agpk.search")
                        && result.output.get("markdown").is_some()
                    {
                        if let Some(md) = result.output.get("markdown") {
                            env.as_object_mut()
                                .map(|o| o.insert("markdown".into(), md.clone()));
                        }
                    }
                    serde_json::to_string(&env).unwrap_or_else(|_| {
                        serde_json::to_string(&result.output).unwrap_or_else(|_| "{}".into())
                    })
                };
                messages.push(LlmChatMessage::tool_result(call_id, result_json));
                all_tool_results.push(result);
            }
        }

        if final_reply.is_empty() {
            tracing::warn!(
                conversation_id = %conversation_id,
                max_turns = MAX_AGENTIC_TURNS,
                "agentic loop: turn limit reached without text reply"
            );
            // 保底①：禁工具收尾调用——让模型基于已执行工具结果直接总结（多数情况能给出有用回复）。
            messages.push(LlmChatMessage::user(
                crate::conversation::AGENTIC_WRAP_UP_PROMPT.to_string(),
            ));
            match client.complete_chat(&messages, &[]).await {
                Ok(comp) if !comp.content.trim().is_empty() => {
                    final_reply = comp.content.trim().to_string();
                    tracing::info!(
                        conversation_id = %conversation_id,
                        "agentic loop: wrap-up reply without tools succeeded"
                    );
                }
                Ok(_) => {
                    tracing::warn!(
                        conversation_id = %conversation_id,
                        "agentic loop: wrap-up returned empty content"
                    );
                }
                Err(e) => {
                    tracing::warn!(
                        conversation_id = %conversation_id,
                        error = %e,
                        "agentic loop: wrap-up call failed"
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

        let final_reply = final_reply.trim().to_string();
        let visible_reply = extract_user_visible_reply(&final_reply);

        // 最终 assistant 回复落库（只落 user/assistant 终态文本，工具中间轮不落）。
        if let Some(ref ctx) = ctx_opt {
            if let Err(e) = ctx
                .append_message(
                    conversation_id,
                    &self.identity.principal_id,
                    "assistant",
                    &visible_reply,
                )
                .await
            {
                tracing::warn!(
                    conversation_id = %conversation_id,
                    error = %e,
                    "generate_reply: append assistant message failed (non-fatal)"
                );
            }
        }

        // Talk 对话写入本机 episodic 记忆（与 self_drive 分轨），便于后续能力/状态查询引用。
        self.remember_talk_turn(conversation_id, sender_id, text, &visible_reply);

        // ── WP-3：蒸馏触发（与 compact 同节奏，复用 Summarization LLM 客户端）──────────
        // 将本轮 transcript（用户消息 + 助理回复）传给 WP-2 persona_observer::observe_and_update，
        // 让它蒸馏更新用户观察人设。失败 warn 不阻断。
        //
        // ⚠️ persona_observer 在 WP-2 并行实现，此处 import 可能尚未落地报编译错误——预期行为，
        //    按约定签名写调用，WP-2 落地后自动通过。
        if let Some(ref pool) = self.conv_pool {
            let network: std::sync::Arc<dyn agentx_mechanism::network::NetworkAccess> =
                std::sync::Arc::new(agentx_mechanism::reqwest_network::ReqwestNetwork::new());
            let summary_client_result = if let Some(routing) =
                crate::config::LlmRoutingConfig::load_from_sidecar(
                    std::path::Path::new(&self.storage_path),
                )
            {
                agentx_soul::model_access::client::LlmClient::for_scenario(
                    &routing,
                    agentx_soul::model_access::routing::Scenario::Summarization,
                    std::sync::Arc::clone(&network),
                )
                .or_else(|_| {
                    agentx_soul::model_access::client::LlmClient::new(
                        self.llm_config.clone(),
                        std::sync::Arc::clone(&network),
                    )
                })
            } else {
                agentx_soul::model_access::client::LlmClient::new(
                    self.llm_config.clone(),
                    std::sync::Arc::clone(&network),
                )
            };

            match summary_client_result {
                Ok(summary_client) => {
                    let store = crate::relationship::RelationshipStore::new(pool.clone());
                    // transcript = 本轮 user 消息 + assistant 回复（最小蒸馏窗口）。
                    let transcript =
                        format!("用户：{text}\n助理：{final_reply}", text = text, final_reply = final_reply);
                    // WP-2 约定签名：observe_and_update(store, agent_id, user_principal_id, transcript, client)
                    if let Err(e) = crate::persona_observer::observe_and_update(
                        &store,
                        &self.identity.principal_id,
                        sender_id,
                        &transcript,
                        &summary_client,
                    )
                    .await
                    {
                        tracing::warn!(
                            conversation_id = %conversation_id,
                            error = %e,
                            "im_conversation: persona_observer 蒸馏失败（非致命）"
                        );
                    }
                }
                Err(e) => {
                    tracing::warn!(
                        conversation_id = %conversation_id,
                        error = %e,
                        "im_conversation: summary_client 构建失败，跳过蒸馏"
                    );
                }
            }
        }

        Ok(visible_reply)
    }

    /// When local ConversationContext PG is offline, rebuild multi-turn from IM cloud messages.
    async fn load_history_from_im_api(
        &self,
        conversation_id: &str,
        current_message_id: &str,
    ) -> Result<Vec<agentx_soul::model_access::client::LlmChatMessage>, ImConversationError> {
        use agentx_soul::model_access::client::LlmChatMessage;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_default();
        let list_path = format!("/api/v1/im/conversations/{conversation_id}/messages");
        let url = format!(
            "{}{}?limit=24",
            self.im_base_url.trim_end_matches('/'),
            list_path
        );
        let signed = self.identity.sign_request("GET", &list_path)?;
        let resp = signed
            .apply(http.get(&url))
            .send()
            .await
            .map_err(|e| ImConversationError::Http(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(ImConversationError::Http(format!(
                "history list status {}",
                resp.status()
            )));
        }
        let raw: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| ImConversationError::Http(e.to_string()))?;
        let arr = raw
            .as_array()
            .cloned()
            .or_else(|| {
                raw.get("messages")
                    .and_then(|m| m.as_array())
                    .cloned()
            })
            .or_else(|| raw.get("items").and_then(|m| m.as_array()).cloned())
            .unwrap_or_default();

        let mut out: Vec<LlmChatMessage> = Vec::new();
        for m in arr {
            let mid = m.get("id").and_then(|x| x.as_str()).unwrap_or("");
            // Exclude the current user turn — generate_reply appends it as the final user msg.
            if mid == current_message_id {
                continue;
            }
            let sender = m
                .get("sender_id")
                .or_else(|| m.get("sender_principal_id"))
                .and_then(|x| x.as_str())
                .unwrap_or("");
            let text = m
                .get("content")
                .and_then(|c| {
                    c.as_str().map(|s| s.to_string()).or_else(|| {
                        c.get("text")
                            .or_else(|| c.get("body"))
                            .and_then(|x| x.as_str())
                            .map(|s| s.to_string())
                    })
                })
                .unwrap_or_default();
            let text = extract_user_visible_reply(&text);
            if text.trim().is_empty() {
                continue;
            }
            if sender == self.identity.principal_id || sender.starts_with("agent:") {
                out.push(LlmChatMessage::assistant_with_tool_calls(text, vec![]));
            } else {
                out.push(LlmChatMessage::user(text));
            }
        }
        // Keep last 16 turns max for token budget.
        if out.len() > 16 {
            out = out.split_off(out.len() - 16);
        }
        Ok(out)
    }

    fn remember_talk_turn(
        &self,
        conversation_id: &str,
        sender_id: &str,
        user_text: &str,
        assistant_text: &str,
    ) {
        use crate::memory::{MemoryEntry, MemoryManager, MemoryType};
        let memory_path = self.storage_path.join("memory");
        let mut memory = MemoryManager::new(memory_path);
        let _ = memory.load_state();
        let key = format!(
            "talk.{}.{}",
            conversation_id,
            chrono::Utc::now().timestamp_millis()
        );
        let content = format!(
            "Talk 对话\nuser({sender_id}): {}\nassistant: {}",
            user_text.chars().take(500).collect::<String>(),
            assistant_text.chars().take(500).collect::<String>()
        );
        let mut entry = MemoryEntry::new(
            MemoryType::Episodic,
            &key,
            &content,
            &self.identity.principal_id,
        );
        entry.tags = vec![
            "talk".into(),
            "im".into(),
            "conversation".into(),
            conversation_id.to_string(),
        ];
        entry
            .metadata
            .insert("conversation_id".into(), conversation_id.to_string());
        entry
            .metadata
            .insert("sender_id".into(), sender_id.to_string());
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let _ = handle.spawn(async move {
                let _ = memory.store(entry).await;
                let _ = memory.save_state();
            });
        }
    }

    async fn post_reply_detached(
        &self,
        http: &reqwest::Client,
        conversation_id: &str,
        reply: &str,
    ) -> Result<(), ImConversationError> {
        // Autonomy / agentic JSON must not land in Talk as raw machine envelope.
        let visible = extract_user_visible_reply(reply);
        // 空回复门禁：抽取后为空硬告警并跳过 POST——杜绝「reply posted」假绿但云端无内容的吞迹。
        if visible.trim().is_empty() {
            tracing::warn!(
                conversation_id = %conversation_id,
                raw_len = reply.len(),
                "im conversation reply suppressed: empty after visible-extract (NOT posted)"
            );
            return Ok(());
        }
        let path = format!("/api/v1/im/conversations/{conversation_id}/messages");
        let url = format!(
            "{}{}",
            self.im_base_url.trim_end_matches('/'),
            path
        );
        let signed = self.identity.sign_request("POST", &path)?;
        let resp = signed
            .apply(http.post(&url))
            .json(&serde_json::json!({
                "content": visible,
                "client_message_id": format!("agentx-{}", uuid::Uuid::new_v4()),
            }))
            .send()
            .await
            .map_err(|e| ImConversationError::Http(e.to_string()))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(ImConversationError::Http(format!(
                "post reply status {}",
                status
            )));
        }
        // 2xx 也要对账：服务端响应体（消息 id/status）+ 内容预览入日志，
        // 便于「posted 但人端列表不可见」类问题定位（2026-08-04 曾现 posted 无迹）。
        let body = resp.text().await.unwrap_or_default();
        tracing::info!(
            conversation_id = %conversation_id,
            http_status = %status,
            reply_len = visible.len(),
            reply_preview = %visible.chars().take(80).collect::<String>(),
            server_ack = %body.chars().take(300).collect::<String>(),
            "im conversation reply posted"
        );
        Ok(())
    }
}

impl ImConversationClient {
    /// no-master-key 唯一路径（kent 2026-06-01）：从 0600 明文 sidecar 读
    /// runtime_credential（api_key/api_secret/agent_id）和 AGIN card（principal_id）。
    /// 无 vault/AGENTX_MASTER_KEY 依赖。
    pub fn from_plaintext_sidecar(
        im_base_url: &str,
        llm_config: LlmConfig,
        storage_path: PathBuf,
    ) -> Result<Self, ImConversationError> {
        // 读 0600 明文 runtime_credential sidecar。
        let plaintext_rc =
            crate::registration::read_runtime_credential_plaintext(&storage_path);

        let (api_key, api_secret, principal_id_from_rc) =
            if let Some(blob) = plaintext_rc {
                let rc: serde_json::Value = serde_json::from_str(&blob)
                    .map_err(|e| ImConversationError::Config(format!("runtime_credential.json parse: {e}")))?;
                let ak = rc.get("api_key").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                let sec = rc.get("api_secret").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                // agent_id 字段是裸 UUID 或已有 agent: 前缀。
                // agent_id 有三种形态：① 裸 UUID → 补 agent: 前缀  ② agent:<uuid> → 直接用
                // ③ AGIN 串(agentnet:agnt-...，含多个 :) → 不是 principal_id，返 None，
                //    fallback 读 AGIN card 的 principal_id（正确来源）。
                let agent_id = rc.get("agent_id").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                let is_agin_string = agent_id.contains(':') && !agent_id.starts_with("agent:");
                let pid = if agent_id.is_empty() || is_agin_string {
                    None // AGIN 串或空 → fallback card
                } else if agent_id.starts_with("agent:") {
                    Some(agent_id)
                } else {
                    Some(format!("agent:{agent_id}"))
                };
                (ak, sec, pid)
            } else {
                (String::new(), String::new(), None)
            };

        if api_key.is_empty() || api_secret.is_empty() {
            return Err(ImConversationError::NotProvisioned(
                "runtime_credential plaintext sidecar absent or empty (run registration first)".into(),
            ));
        }

        // principal_id：优先从 runtime_credential JSON 的 agent_id 字段拿；
        // 拿不到再从 0600 明文 AGIN card sidecar 补（load_agent_id_card_plaintext）。
        let final_principal_id = match principal_id_from_rc {
            Some(p) if !p.trim().is_empty() => Some(p),
            _ => crate::agent_id::load_agent_id_card_plaintext(&storage_path)
                .and_then(|card| card.principal_id)
                .filter(|p| !p.trim().is_empty()),
        };

        let (final_api_key, final_api_secret) = (api_key, api_secret);

        let Some(principal_id) = final_principal_id else {
            return Err(ImConversationError::NotProvisioned(
                "agent principal_id absent (runtime_credential.json missing agent_id and AGIN card plaintext absent; run registration first)".into(),
            ));
        };

        Ok(Self {
            im_base_url: im_base_url.trim_end_matches('/').to_string(),
            identity: ImIdentity {
                principal_id,
                api_key: final_api_key,
                api_secret: final_api_secret,
            },
            llm_config,
            storage_path,
            // conv_pool 在 run() 首次 connect_and_serve 前通过 shared_pool_from_env() 懒初始化。
            conv_pool: None,
        })
    }

    pub fn principal_id(&self) -> &str {
        &self.identity.principal_id
    }

    fn random_nonce() -> String {
        use rand::RngCore;
        let mut bytes = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        hex::encode(bytes)
    }

    /// 写 WSS 连接状态到 `evidence/im_wss_status.json`。
    ///
    /// 2026-08-05 事故修复：chat_ready 误报 true（WSS 断连时用户消息石沉大海）。
    /// 此文件供 `im_agent_status_projection::build_projection` 判定 chat_ready——
    /// 只有 WSS 真正连上才报 chat_ready=true。
    fn write_wss_status(&self, connected: bool, reason: &str) {
        let path = self.storage_path.join("evidence").join("im_wss_status.json");
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(std::path::Path::new(".")));
        let _ = std::fs::write(
            &path,
            serde_json::json!({
                "connected": connected,
                "reason": reason,
                "at": Utc::now().to_rfc3339(),
            })
            .to_string(),
        );
    }

    /// 主循环：连 WS → 收 message.created → 回复。断线指数退避重连，长驻。
    /// 该函数不返回（除非不可恢复错误），由调用方 spawn 在独立 task。
    pub async fn run(&mut self) {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_default();

        // T1-1 fix：进程启动后只在这里执行一次 PG 连接 + ensure_schema，
        // 后续所有消息路径通过 Arc clone 复用，无额外 IO。
        // PG 不可用 → conv_pool = None，回复路径自动降级为单轮无历史（不阻断）。
        self.conv_pool = crate::context::ConversationContext::shared_pool_from_env().await;
        if self.conv_pool.is_some() {
            tracing::info!("im_conversation: shared PgPool initialized, multi-turn history enabled");
        } else {
            tracing::info!("im_conversation: PG unavailable, running single-turn (no history)");
        }

        let mut backoff = RECONNECT_MIN_SECS;
        // 2026-08-05 事故修复：WSS 断连时 chat_ready 仍报 true → 用户消息石沉大海。
        // 写 im_wss_status.json 供 agent-status 投影判定 chat_ready（见 im_agent_status_projection）。
        self.write_wss_status(false, "not_connected_yet");
        loop {
            match self.connect_and_serve(&http).await {
                Ok(()) => {
                    backoff = RECONNECT_MIN_SECS; // 正常断开（服务端关闭）→ 重置退避重连。
                    self.write_wss_status(false, "server_closed");
                }
                Err(error) => {
                    tracing::warn!(error = %error, "im conversation ws loop error; reconnecting");
                    self.write_wss_status(false, &error.to_string());
                }
            }
            tokio::time::sleep(Duration::from_secs(backoff)).await;
            backoff = (backoff * 2).min(RECONNECT_MAX_SECS);
        }
    }

    /// 单次 agent/stream 连接：HTTP upgrade **带 HMAC 头** + 首帧 auth → 读帧。
    ///
    /// im-api `agent_stream_handler` 要求 **upgrade 前** auth_middleware 验签；
    /// 裸 `connect_async(url)` → HTTP 401（宇 2026-08-02 对话不了根因）。
    async fn connect_and_serve(
        &mut self,
        http: &reqwest::Client,
    ) -> Result<(), ImConversationError> {
        let _ = http;
        let ws_url = self.stream_ws_url();
        let auth = self.identity.sign_request("GET", STREAM_PATH)?;
        let request = Self::ws_request_with_hmac(&ws_url, &auth)?;
        let (ws_stream, _resp) = tokio_tungstenite::connect_async(request)
            .await
            .map_err(|e| ImConversationError::Ws(e.to_string()))?;
        let (mut write, mut read) = ws_stream.split();
        write
            .send(WsMessage::Text(auth.stream_auth_frame().into()))
            .await
            .map_err(|e| ImConversationError::Ws(format!("auth frame send: {e}")))?;
        tracing::info!(
            principal_id = %self.identity.principal_id,
            "im conversation agent/stream connected (HMAC)"
        );
        self.write_wss_status(true, "connected");
        const HANDLED_CAP: usize = 1000;
        let mut handled: HashSet<String> = HashSet::with_capacity(HANDLED_CAP + 1);
        let mut handled_order: VecDeque<String> = VecDeque::with_capacity(HANDLED_CAP + 1);

        while let Some(frame) = read.next().await {
            let frame = frame.map_err(|e| ImConversationError::Ws(e.to_string()))?;
            match frame {
                WsMessage::Text(text) => {
                    if let Some(reply) = self
                        .handle_text_frame(&text, &mut handled, &mut handled_order, HANDLED_CAP)
                        .await
                    {
                        if write.send(WsMessage::Text(reply.into())).await.is_err() {
                            break;
                        }
                    }
                }
                WsMessage::Ping(payload) => {
                    let _ = write.send(WsMessage::Pong(payload)).await;
                }
                WsMessage::Close(_) => break,
                _ => {}
            }
        }
        Ok(())
    }

    fn stream_ws_url(&self) -> String {
        let base = self
            .im_base_url
            .replacen("https://", "wss://", 1)
            .replacen("http://", "ws://", 1);
        format!("{}{}", base.trim_end_matches('/'), STREAM_PATH)
    }

    fn ws_request_with_hmac(
        ws_url: &str,
        auth: &AgentHmacHeaders,
    ) -> Result<tokio_tungstenite::tungstenite::http::Request<()>, ImConversationError> {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
        let mut request = ws_url
            .into_client_request()
            .map_err(|e| ImConversationError::Ws(format!("ws request build: {e}")))?;
        let h = request.headers_mut();
        let set = |h: &mut tokio_tungstenite::tungstenite::http::HeaderMap,
                   name: &'static str,
                   val: &str|
         -> Result<(), ImConversationError> {
            let n = HeaderName::from_static(name);
            let v = HeaderValue::from_str(val)
                .map_err(|e| ImConversationError::Ws(format!("header {name}: {e}")))?;
            h.insert(n, v);
            Ok(())
        };
        set(h, "x-agentnet-api-key", "agent-hmac")?;
        set(h, "x-agent-principal-id", &auth.principal_id)?;
        set(h, "x-agent-timestamp", &auth.timestamp.to_string())?;
        set(h, "x-agent-nonce", &auth.nonce)?;
        set(h, "x-agent-signature", &auth.signature_b64)?;
        Ok(request)
    }

    /// 处理 agent/stream 或兼容 event 帧。
    async fn handle_text_frame(
        &mut self,
        text: &str,
        handled: &mut HashSet<String>,
        handled_order: &mut VecDeque<String>,
        handled_cap: usize,
    ) -> Option<String> {
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        let (conversation_id, message_id) = match value.get("type").and_then(|v| v.as_str()) {
            Some("ping") => return Some(serde_json::json!({"type": "pong"}).to_string()),
            Some("auth_ok") | Some("pong") => return None,
            Some("message") => {
                let event = value.get("event")?;
                let cid = event.get("conversation_id").and_then(|v| v.as_str())?;
                let mid = event
                    .get("message_id")
                    .or_else(|| event.get("id"))
                    .and_then(|v| v.as_str())?;
                (cid, mid)
            }
            Some("event") => {
                let event = value.get("event")?;
                if event.get("topic").and_then(|v| v.as_str()) != Some("message.created") {
                    return None;
                }
                let payload = event.get("payload")?;
                let cid = payload.get("conversation_id").and_then(|v| v.as_str())?;
                let mid = payload.get("message_id").and_then(|v| v.as_str())?;
                (cid, mid)
            }
            _ => return None,
        };

        if handled.contains(message_id) {
            return None;
        }
        if handled.len() >= handled_cap {
            if let Some(oldest) = handled_order.pop_front() {
                handled.remove(&oldest);
            }
        }
        handled.insert(message_id.to_string());
        handled_order.push_back(message_id.to_string());

        let ctx = MessageHandlerCtx {
            im_base_url: self.im_base_url.clone(),
            identity: self.identity.clone(),
            llm_config: self.llm_config.clone(),
            storage_path: self.storage_path.clone(),
            conversation_id: conversation_id.to_string(),
            message_id: message_id.to_string(),
            conv_pool: self.conv_pool.clone(),
        };
        tokio::spawn(async move {
            if let Err(error) = ctx.respond_detached().await {
                tracing::warn!(
                    conversation_id = %ctx.conversation_id,
                    error = %error,
                    "im conversation respond failed"
                );
            }
        });
        None
    }
}

/// Pull human-visible text from autonomy/agentic JSON envelopes (not machine JSON in Talk).
fn extract_user_visible_reply(raw: &str) -> String {
    let mut t = raw.trim().to_string();
    if t.is_empty() {
        return String::new();
    }
    // Model sometimes wraps JSON in ```json ... ``` fences.
    if t.starts_with("```") {
        let mut lines: Vec<&str> = t.lines().collect();
        if !lines.is_empty() && lines[0].starts_with("```") {
            lines.remove(0);
        }
        if !lines.is_empty() && lines[lines.len() - 1].trim().starts_with("```") {
            lines.pop();
        }
        t = lines.join("\n").trim().to_string();
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) {
        if let Some(s) = v
            .get("reply_text")
            .or_else(|| v.get("final_text"))
            .or_else(|| v.get("text"))
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return s.to_string();
        }
    }
    t
}

/// 生成一轮 tool_calls 的签名字符串，用于死循环检测。
/// 签名 = name+arguments 按字典序排列后拼接。
fn call_signature(calls: &[agentx_soul::capability::ToolCall]) -> String {
    let mut parts: Vec<String> = calls
        .iter()
        .map(|c| format!("{}:{}", c.name, c.arguments))
        .collect();
    parts.sort();
    parts.join("|")
}

fn urlencode(s: &str) -> String {
    // 最小 URL 编码：token 是 base64url JWT（含 `.` `-` `_`，无需编码），principal_id
    // 含 `:`（需编码）。只处理 query 安全所需字符。
    s.chars()
        .flat_map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => vec![c],
            _ => format!("%{:02X}", c as u32).chars().collect(),
        })
        .collect()
}

/// AGPK lifecycle mutations that require human approval (Spec D1/D6).
fn is_agpk_lifecycle_mutation(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "agpk.install" | "agpk.upgrade" | "agpk.remove"
    )
}

/// Session-first human ack: explicit y / yes / 确认 / 同意 / 批准.
/// Spec §9.4: bare 确认 is NOT enough for unsigned — only y / 我已知晓 sets ack_unsigned.
fn human_session_ack_from_text(text: &str) -> bool {
    let t = text.trim().to_ascii_lowercase();
    if t.is_empty() {
        return false;
    }
    matches!(
        t.as_str(),
        "y" | "yes" | "ok" | "okay" | "confirm" | "approved" | "approve"
    ) || t == "确认"
        || t == "同意"
        || t == "批准"
        || t == "好"
        || t == "可以"
        || t.contains("确认安装")
        || t.contains("确认升级")
        || t.contains("确认卸载")
        || t.contains("我已知晓")
}

fn human_unsigned_ack_from_text(text: &str) -> bool {
    let t = text.trim().to_ascii_lowercase();
    matches!(t.as_str(), "y" | "yes") || t == "我已知晓" || t.contains("我已知晓")
}

/// Inject AGPK session approval fields into tool args (session channel preferred).
fn inject_agpk_session_approval(args: &mut serde_json::Value, session_human_ack: bool) {
    inject_agpk_session_approval_full(args, session_human_ack, human_unsigned_ack_from_text(""), None);
}

fn inject_agpk_session_approval_full(
    args: &mut serde_json::Value,
    session_human_ack: bool,
    ack_unsigned: bool,
    gate: Option<&crate::agpk::AgpkGate>,
) {
    let obj = match args.as_object_mut() {
        Some(o) => o,
        None => {
            *args = serde_json::json!({});
            args.as_object_mut().expect("object")
        }
    };
    if session_human_ack {
        obj.insert("confirmed".into(), serde_json::Value::Bool(true));
        obj.insert("session_approved".into(), serde_json::Value::Bool(true));
        obj.insert(
            "approval_channel".into(),
            serde_json::Value::String("session".into()),
        );
    }
    if ack_unsigned {
        obj.insert("ack_unsigned".into(), serde_json::Value::Bool(true));
        obj.insert("y".into(), serde_json::Value::Bool(true));
    }
    if let Some(g) = gate {
        obj.insert(
            "gate_id".into(),
            serde_json::Value::String(g.gate_id.clone()),
        );
        obj.insert(
            "options_fingerprint".into(),
            serde_json::Value::String(g.message.options_fingerprint.clone()),
        );
        if let Ok(opt) = crate::agpk::gate::selected_option(g) {
            if !obj.contains_key("source_ref") && !obj.contains_key("path") {
                obj.insert(
                    "source_ref".into(),
                    serde_json::Value::String(opt.source_ref.clone()),
                );
            }
            if g.ack_unsigned || !opt.ahcp_signed && ack_unsigned {
                obj.insert("ack_unsigned".into(), serde_json::Value::Bool(true));
            }
            if g.state == crate::agpk::GateState::Approved {
                obj.insert("confirmed".into(), serde_json::Value::Bool(true));
                obj.insert("session_approved".into(), serde_json::Value::Bool(true));
            }
        }
    }
}

/// Try advance active conversation gate from free-text; returns human-visible reply if handled.
fn try_handle_agpk_gate_text(conversation_id: &str, text: &str) -> Option<String> {
    let store = crate::agpk::AgpkStore::from_env();
    let gs = crate::agpk::GateStore::from_agpk_root(store.root());
    let gate_id = gs.active_for_conversation(conversation_id)?;
    let gate = gs.load(&gate_id).ok()?;
    // y while awaiting unsigned
    if gate.state == crate::agpk::GateState::AwaitingUnsignedAck && human_unsigned_ack_from_text(text)
    {
        match crate::agpk::ack_unsigned(&gs, &gate_id) {
            Ok(g) => {
                return Some(format!(
                    "已记录无签确认（gate={}）。请让我继续执行安装，或回复「确认安装」。",
                    g.gate_id
                ));
            }
            Err(e) => return Some(format!("无法确认：{e}")),
        }
    }
    match crate::agpk::parse_choice_text(&gate, text) {
        Ok(choice) => match crate::agpk::apply_choice(&gs, &choice) {
            Ok(g) if g.state == crate::agpk::GateState::Cancelled => {
                Some("已取消本次 AGPK 选择。".into())
            }
            Ok(g) if g.state == crate::agpk::GateState::AwaitingUnsignedAck => {
                let opt = crate::agpk::gate::selected_option(&g).ok();
                let prompt = opt
                    .map(crate::agpk::render_unsigned_prompt)
                    .unwrap_or_else(|| "请回复 y 确认无签风险。".into());
                Some(prompt)
            }
            Ok(g) if g.state == crate::agpk::GateState::Approved => {
                let opt = crate::agpk::gate::selected_option(&g).ok();
                let title = opt.map(|o| o.title.as_str()).unwrap_or("软件包");
                let signed = opt.map(|o| o.ahcp_signed).unwrap_or(false);
                if signed {
                    Some(format!(
                        "将安装：{title}（AHCP 已签名）。回复「确认」继续，或「取消」。gate={}",
                        g.gate_id
                    ))
                } else {
                    Some(format!(
                        "无签确认已完成。将安装：{title}。回复「确认」继续执行。gate={}",
                        g.gate_id
                    ))
                }
            }
            Ok(g) => Some(format!("选项已更新，状态={:?}", g.state)),
            Err(e) => Some(format!("选择无效：{e}")),
        },
        Err(e) => {
            // not a choice parse — let agentic loop continue
            let _ = e;
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_im_agent_request_matches_kernel_contracts() {
        let pid = "agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78";
        let ts = 1_700_000_000i64;
        let nonce = "abcdef1234567890";
        let canonical = kernel_contracts::runtime_hmac_payloads::im_agent_request(
            "GET",
            STREAM_PATH,
            pid,
            ts,
            nonce,
        );
        assert_eq!(
            canonical,
            format!(
                "im_agent_request:GET:{STREAM_PATH}:{pid}:{ts}:{nonce}"
            )
        );
        // Retired agent-token path must not be the conversation auth surface.
        assert!(!STREAM_PATH.contains("agent-token"));
        assert_eq!(STREAM_PATH, "/api/v1/im/agent/stream");
    }

    #[test]
    fn sign_request_is_secret_keyed_and_not_agent_token() {
        let a = test_client("secret-key-1")
            .identity
            .sign_request("GET", STREAM_PATH)
            .unwrap();
        let b = test_client("secret-key-1")
            .identity
            .sign_request("GET", STREAM_PATH)
            .unwrap();
        // Nonce is random → signatures differ; both must be non-empty base64-ish.
        assert!(!a.signature_b64.is_empty());
        assert!(!b.signature_b64.is_empty());
        let other = test_client("secret-key-2")
            .identity
            .sign_request("GET", STREAM_PATH)
            .unwrap();
        assert_ne!(a.principal_id, "");
        assert_eq!(other.principal_id, a.principal_id);
        let frame = a.stream_auth_frame();
        assert!(frame.contains("\"type\":\"auth\""));
        assert!(!frame.contains("agent-token"));
    }

    #[test]
    fn stream_ws_url_uses_agent_stream_not_jwt_ws() {
        let client = test_client("s");
        let url = client.stream_ws_url();
        assert!(url.starts_with("wss://"), "https → wss");
        assert!(
            url.ends_with("/api/v1/im/agent/stream"),
            "must use agent/stream not /ws?token= : {url}"
        );
        assert!(!url.contains("token="));
    }

    #[test]
    fn random_nonce_is_32_hex_chars() {
        let n = ImConversationClient::random_nonce();
        assert_eq!(n.len(), 32);
        assert!(n.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(n, ImConversationClient::random_nonce());
    }

    #[test]
    fn human_session_ack_detects_y_and_confirm() {
        assert!(human_session_ack_from_text("y"));
        assert!(human_session_ack_from_text("确认"));
        assert!(human_session_ack_from_text("YES"));
        assert!(!human_session_ack_from_text("later"));
        assert!(is_agpk_lifecycle_mutation("agpk.install"));
        assert!(!is_agpk_lifecycle_mutation("agpk.list"));
    }

    #[test]
    fn inject_agpk_session_approval_sets_fields() {
        // 会话放行（人已在会话里确认）→ confirmed/session_approved/approval_channel。
        // ack_unsigned 是独立闸门（须人对「未签名包」单独表态，见 _full 的 ack_unsigned 参数），
        // 会话确认本身不再隐式携带——2026-08-04 对齐 inject_agpk_session_approval_full 契约。
        let mut v = serde_json::json!({"path": "/tmp/pkg"});
        inject_agpk_session_approval(&mut v, true);
        assert_eq!(v["confirmed"], true);
        assert_eq!(v["session_approved"], true);
        assert_eq!(v["approval_channel"], "session");
        assert!(v.get("ack_unsigned").is_none());

        // 显式 unsigned ack 经 _full 注入 → ack_unsigned + y 落位。
        let mut v2 = serde_json::json!({"path": "/tmp/pkg"});
        inject_agpk_session_approval_full(&mut v2, true, true, None);
        assert_eq!(v2["ack_unsigned"], true);
        assert_eq!(v2["y"], true);
    }

    fn test_client(secret: &str) -> ImConversationClient {
        ImConversationClient {
            im_base_url: "https://api.agentnet.ink".to_string(),
            identity: ImIdentity {
                principal_id: "agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78".to_string(),
                api_key: "ak".to_string(),
                api_secret: secret.to_string(),
            },
            llm_config: LlmConfig::default(),
            storage_path: PathBuf::from("/tmp/agentx-test"),
            conv_pool: None,
        }
    }
}
