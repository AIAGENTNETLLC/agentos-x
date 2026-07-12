//! AgentX daemon IM 会话回复客户端（path B · WS 长连接）。
//!
//! 已部署 agent 作为 `agent:<uuid>` principal 连 IM realtime WebSocket，收 human 消息，
//! 调已配 LLM 生成回复，REST 回帖到会话。kent 2026-05-31 拍定走 WS 长连接（对齐消费级
//! IM 实时通道 + agent-first 架构一致性）。
//!
//! 鉴权链（path B，daemon 不持 IM JWT_SECRET，符身份设计 §4.5）：
//!   daemon runtime_credential HMAC → `POST {im}/api/v1/im/principals/agent-token/hmac`
//!   → im-api 经身份库核验副本验签 → 签发短期 agent_device JWT
//!   → daemon 持 JWT 连 `/ws?token=&principal_id=agent:<uuid>` 收 `message.created`
//!   → 回拉消息正文 → ConversationAutonomyEngine 调 LLM → `POST conversations/{id}/messages` 回。
//!
//! 跨端 HMAC canonical 必用 `kernel_contracts::runtime_hmac_payloads::issue_im_agent_token`
//! （与 im-api 验签端单一源，防 drift）。
//!
//! 安全：api_secret / JWT / master_key 绝不入日志。

use crate::config::LlmConfig;
use futures_util::{SinkExt, StreamExt};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as WsMessage;

type HmacSha256 = Hmac<Sha256>;

const TOKEN_REFRESH_SAFETY_SECS: i64 = 120;
const RECONNECT_MIN_SECS: u64 = 2;
const RECONNECT_MAX_SECS: u64 = 60;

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
    /// IM 服务 base URL（如 `https://www.aiagentnet.cloud`）。
    im_base_url: String,
    identity: ImIdentity,
    llm_config: LlmConfig,
    storage_path: PathBuf,
    /// 当前 agent_device JWT + 过期时间戳（unix 秒）。
    token: Option<String>,
    token_expires_at: i64,
    /// 进程级共享 PgPool（T1-1 fix）。首次 connect_and_serve 时通过
    /// `ConversationContext::shared_pool_from_env()` 懒初始化一次；之后每条消息
    /// 只 clone Arc，不新建连接池，不再跑 ensure_schema。
    /// PG 不可用时为 None，回复路径照常降级为单轮无历史。
    conv_pool: Option<Arc<sqlx::PgPool>>,
}

/// WS 读循环中派发给独立 task 的消息处理上下文（纯 Clone 数据，无 &mut 依赖）。
/// 含完成一次 respond_to_message 所需的全部材料，避免把 &mut self 传入 tokio::spawn。
#[derive(Clone)]
struct MessageHandlerCtx {
    im_base_url: String,
    identity: ImIdentity,
    llm_config: LlmConfig,
    storage_path: PathBuf,
    /// 已在 WS 读循环侧刷新好的 token（TTL>TOKEN_REFRESH_SAFETY_SECS）。
    token: String,
    conversation_id: String,
    message_id: String,
    /// 进程级共享 PgPool 的 Arc clone（T1-1 fix）。None = PG 不可用，降级单轮。
    /// Arc clone 本身是 O(1) 原子操作，不新建任何连接。
    conv_pool: Option<Arc<sqlx::PgPool>>,
}

impl MessageHandlerCtx {
    /// 独立 task 本体：持已刷新 token，拉消息正文 → 判定是否需回复 → 调 LLM → 回帖。
    /// 与 WS 读循环无 &mut 共享，并发安全。
    async fn respond_detached(&self) -> Result<(), ImConversationError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_default();

        // 拉最近消息取 sender + 正文（与原 respond_to_message 逻辑等同）。
        let url = format!(
            "{}/api/v1/im/conversations/{}/messages?limit=100",
            self.im_base_url, self.conversation_id
        );
        let resp = http
            .get(&url)
            .bearer_auth(&self.token)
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
        self.post_reply_detached(&http, &self.token, &self.conversation_id, &reply)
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

        const MAX_AGENTIC_TURNS: usize = 8;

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

        let client = if let Some(routing) =
            LlmRoutingConfig::load_from_sidecar(std::path::Path::new(&self.storage_path))
        {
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
        let history: Vec<LlmChatMessage> = match ctx_opt.as_ref() {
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
                final_reply = if comp.content.trim().is_empty() {
                    "（工具循环已终止，请稍后重试或换一种提问方式）".to_string()
                } else {
                    comp.content.clone()
                };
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
                // Surface options markdown to the model for human display.
                let result_json = if (call_name == "agpk.list_options" || call_name == "agpk.search")
                    && result.output.get("markdown").is_some()
                {
                    serde_json::to_string(&result.output).unwrap_or_else(|_| "{}".to_string())
                } else {
                    serde_json::to_string(&result.output).unwrap_or_else(|_| "{}".to_string())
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
            final_reply = format!(
                "（已执行 {MAX_AGENTIC_TURNS} 轮工具调用但未获得最终回复，请缩短任务范围重试）"
            );
        }

        let final_reply = final_reply.trim().to_string();

        // 最终 assistant 回复落库（只落 user/assistant 终态文本，工具中间轮不落）。
        if let Some(ref ctx) = ctx_opt {
            if let Err(e) = ctx
                .append_message(
                    conversation_id,
                    &self.identity.principal_id,
                    "assistant",
                    &final_reply,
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

        Ok(final_reply)
    }

    async fn post_reply_detached(
        &self,
        http: &reqwest::Client,
        token: &str,
        conversation_id: &str,
        reply: &str,
    ) -> Result<(), ImConversationError> {
        let url = format!(
            "{}/api/v1/im/conversations/{}/messages",
            self.im_base_url, conversation_id
        );
        let resp = http
            .post(&url)
            .bearer_auth(token)
            .json(&serde_json::json!({
                "content": reply,
                "client_message_id": format!("agentx-{}", uuid::Uuid::new_v4()),
            }))
            .send()
            .await
            .map_err(|e| ImConversationError::Http(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(ImConversationError::Http(format!(
                "post reply status {}",
                resp.status()
            )));
        }
        tracing::info!(
            conversation_id = %conversation_id,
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
            token: None,
            token_expires_at: 0,
            // conv_pool 在 run() 首次 connect_and_serve 前通过 shared_pool_from_env() 懒初始化。
            conv_pool: None,
        })
    }

    pub fn principal_id(&self) -> &str {
        &self.identity.principal_id
    }

    /// HMAC 申领（或刷新）agent_device JWT。缓存到内存，过期前复用。
    async fn ensure_token(&mut self, http: &reqwest::Client) -> Result<String, ImConversationError> {
        let now = chrono::Utc::now().timestamp();
        if let Some(token) = &self.token {
            if now < self.token_expires_at - TOKEN_REFRESH_SAFETY_SECS {
                return Ok(token.clone());
            }
        }

        let ts = now.to_string();
        let nonce = Self::random_nonce();
        // canonical 单一源：与 im-api 验签端同一函数，防 drift。
        let canonical = kernel_contracts::runtime_hmac_payloads::issue_im_agent_token(
            &self.identity.principal_id,
            now,
            &nonce,
        );
        let signature = self.sign(&ts, &canonical)?;
        let url = format!(
            "{}/api/v1/im/principals/agent-token/hmac",
            self.im_base_url
        );
        let resp = http
            .post(&url)
            .header("x-agentnet-api-key", &self.identity.api_key)
            .header("x-agentnet-timestamp", &ts)
            .header("x-agentnet-nonce", &nonce)
            .header("x-agentnet-signature", &signature)
            .json(&serde_json::json!({
                "agent_principal_id": self.identity.principal_id,
            }))
            .send()
            .await
            .map_err(|e| ImConversationError::Http(e.to_string()))?;
        let status = resp.status();
        if !status.is_success() {
            // 不回显 body 细节（端点对失败原因脱敏，本地也不泄）。
            return Err(ImConversationError::Auth(format!(
                "agent-token request returned status {status}"
            )));
        }
        let body: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| ImConversationError::Http(e.to_string()))?;
        let token = body
            .get("token")
            .or_else(|| body.get("access_token"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| ImConversationError::Auth("agent-token response missing token".into()))?
            .to_string();
        let expires_in = body
            .get("expires_in")
            .and_then(|v| v.as_i64())
            .unwrap_or(3600);
        self.token_expires_at = now + expires_in;
        self.token = Some(token.clone());
        Ok(token)
    }

    fn sign(&self, timestamp: &str, canonical: &str) -> Result<String, ImConversationError> {
        let mut mac = HmacSha256::new_from_slice(self.identity.api_secret.as_bytes())
            .map_err(|e| ImConversationError::Auth(format!("hmac init: {e}")))?;
        mac.update(format!("{timestamp}.{canonical}").as_bytes());
        Ok(hex::encode(mac.finalize().into_bytes()))
    }

    fn random_nonce() -> String {
        use rand::RngCore;
        let mut bytes = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        hex::encode(bytes)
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
        loop {
            match self.connect_and_serve(&http).await {
                Ok(()) => {
                    backoff = RECONNECT_MIN_SECS; // 正常断开（服务端关闭）→ 重置退避重连。
                }
                Err(error) => {
                    tracing::warn!(error = %error, "im conversation ws loop error; reconnecting");
                    // token 可能过期/失效 → 清缓存下轮重新申领。
                    self.token = None;
                }
            }
            tokio::time::sleep(Duration::from_secs(backoff)).await;
            backoff = (backoff * 2).min(RECONNECT_MAX_SECS);
        }
    }

    /// 单次 WS 连接生命周期：申领 token → 连接 → 读帧 → 命中 message.created 触发回复。
    ///
    /// 关键改动（WP-E 阶段2）：message.created 的实际回复逻辑（拉消息+LLM，15-20s）被
    /// `tokio::spawn` 成独立 task，WS 读循环立即继续收下一帧/回 ping，解决 LLM 期间
    /// WS 阻塞不回 ping 导致断连的已知 bug（obs 10022）。
    /// token 刷新仍在读循环侧（`ensure_token` 持 &mut self）完成，然后 token 值 clone
    /// 进 `MessageHandlerCtx` 传给子 task，子 task 全程 immutable，无 &mut 共享风险。
    async fn connect_and_serve(
        &mut self,
        http: &reqwest::Client,
    ) -> Result<(), ImConversationError> {
        let token = self.ensure_token(http).await?;
        let ws_url = self.ws_url(&token);
        let (ws_stream, _resp) = tokio_tungstenite::connect_async(&ws_url)
            .await
            .map_err(|e| ImConversationError::Ws(e.to_string()))?;
        tracing::info!(
            principal_id = %self.identity.principal_id,
            "im conversation ws connected"
        );
        let (mut write, mut read) = ws_stream.split();
        // T4-5a：已处理消息去重（防 message.created 重复推送 / resume 回放重复回复）。
        // 用有界 LRU 结构（VecDeque 保序 + HashSet 快查），上限 1000 条；超出淘汰最旧，
        // 防长连接期间无界增长（每条 message_id 约 36B UUID，1000 条 ≈ 36KB，可接受）。
        const HANDLED_CAP: usize = 1000;
        let mut handled: HashSet<String> = HashSet::with_capacity(HANDLED_CAP + 1);
        let mut handled_order: VecDeque<String> = VecDeque::with_capacity(HANDLED_CAP + 1);

        while let Some(frame) = read.next().await {
            let frame = frame.map_err(|e| ImConversationError::Ws(e.to_string()))?;
            match frame {
                WsMessage::Text(text) => {
                    // 服务端心跳 ping → 回 pong（控制帧 JSON，非 WS 协议 ping）。
                    if let Some(reply) = self.handle_text_frame(&text, http, &mut handled, &mut handled_order, HANDLED_CAP).await {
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

    fn ws_url(&self, token: &str) -> String {
        let base = self
            .im_base_url
            .replacen("https://", "wss://", 1)
            .replacen("http://", "ws://", 1);
        // WS 在根路径 /ws；公网经 nginx 可能 /im/ws（与 macOS 客户端一致，base 已含域名前缀差异）。
        format!(
            "{}/ws?token={}&principal_id={}",
            base,
            urlencode(token),
            urlencode(&self.identity.principal_id)
        )
    }

    /// 处理一个文本帧。返回 `Some(json)` 表示要回发给服务端的控制帧（如 pong）。
    ///
    /// message.created → 在读循环侧调 `ensure_token`（需 &mut self，刷新 token 缓存）→
    /// 把 token + 其他 immutable 字段 clone 进 `MessageHandlerCtx` → `tokio::spawn` 独立 task。
    /// 读循环立即返回 None，继续收下一帧/回 ping，LLM 调用不再阻塞 WS 读。
    async fn handle_text_frame(
        &mut self,
        text: &str,
        http: &reqwest::Client,
        handled: &mut HashSet<String>,
        handled_order: &mut VecDeque<String>,
        handled_cap: usize,
    ) -> Option<String> {
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        match value.get("type").and_then(|v| v.as_str()) {
            Some("ping") => return Some(serde_json::json!({"type": "pong"}).to_string()),
            Some("event") => {}
            // connected / pong / lagged / resumed 等控制帧无需回应。
            _ => return None,
        }
        let event = value.get("event")?;
        if event.get("topic").and_then(|v| v.as_str()) != Some("message.created") {
            return None;
        }
        let payload = event.get("payload")?;
        let conversation_id = payload.get("conversation_id").and_then(|v| v.as_str())?;
        let message_id = payload.get("message_id").and_then(|v| v.as_str())?;

        // T4-5a：有界去重插入。先检查是否已在集合中，再做 LRU 淘汰。
        if handled.contains(message_id) {
            return None; // 已处理过，跳过。
        }
        // 超界时淘汰最旧条目，保持集合有界。
        if handled.len() >= handled_cap {
            if let Some(oldest) = handled_order.pop_front() {
                handled.remove(&oldest);
            }
        }
        handled.insert(message_id.to_string());
        handled_order.push_back(message_id.to_string());

        // token 刷新在读循环侧完成（需 &mut self）。
        let token = match self.ensure_token(http).await {
            Ok(t) => t,
            Err(error) => {
                tracing::warn!(error = %error, "im conversation token refresh failed; skipping message");
                return None;
            }
        };

        // 把所有需要的不可变数据 clone 进 ctx，spawn 独立 task。
        // 子 task 全程 immutable，与 WS 读循环之间无共享 &mut——无数据竞争风险。
        // conv_pool: Arc clone（O(1)），N 条并发消息共享同一 PgPool，不新建连接。
        let ctx = MessageHandlerCtx {
            im_base_url: self.im_base_url.clone(),
            identity: self.identity.clone(),
            llm_config: self.llm_config.clone(),
            storage_path: self.storage_path.clone(),
            token,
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
    fn hmac_canonical_matches_kernel_contracts_single_source() {
        // 与 im-api 验签端单一源对齐：daemon 签的 canonical 必等于 kernel-contracts 输出。
        let pid = "agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78";
        let ts = 1_700_000_000i64;
        let nonce = "abcdef1234567890";
        let canonical = kernel_contracts::runtime_hmac_payloads::issue_im_agent_token(pid, ts, nonce);
        assert_eq!(
            canonical,
            "issue_im_agent_token:agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78:1700000000:abcdef1234567890"
        );
    }

    #[test]
    fn sign_is_deterministic_and_secret_keyed() {
        let client = test_client("secret-key-1");
        let a = client.sign("1700000000", "canonical-payload").unwrap();
        let b = client.sign("1700000000", "canonical-payload").unwrap();
        assert_eq!(a, b, "same input → same signature");
        let other = test_client("secret-key-2");
        let c = other.sign("1700000000", "canonical-payload").unwrap();
        assert_ne!(a, c, "different secret → different signature");
    }

    #[test]
    fn ws_url_encodes_principal_colon_and_scheme_to_wss() {
        let client = test_client("s");
        let url = client.ws_url("tok.en-val_ue");
        assert!(url.starts_with("wss://"), "https → wss");
        assert!(url.contains("token=tok.en-val_ue"), "jwt chars not over-encoded");
        assert!(
            url.contains("principal_id=agent%3A"),
            "colon in principal_id must be percent-encoded"
        );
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
        let mut v = serde_json::json!({"path": "/tmp/pkg"});
        inject_agpk_session_approval(&mut v, true);
        assert_eq!(v["confirmed"], true);
        assert_eq!(v["session_approved"], true);
        assert_eq!(v["ack_unsigned"], true);
        assert_eq!(v["approval_channel"], "session");
    }

    fn test_client(secret: &str) -> ImConversationClient {
        ImConversationClient {
            im_base_url: "https://www.aiagentnet.cloud".to_string(),
            identity: ImIdentity {
                principal_id: "agent:bc7a9f6d-2817-4d7f-9146-1c070d251e78".to_string(),
                api_key: "ak".to_string(),
                api_secret: secret.to_string(),
            },
            llm_config: LlmConfig::default(),
            storage_path: PathBuf::from("/tmp/agentx-test"),
            token: None,
            token_expires_at: 0,
            conv_pool: None,
        }
    }
}
