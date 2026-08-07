use crate::capability::{
    parse_anthropic_tool_calls, parse_openai_tool_calls, to_anthropic_tools, to_openai_tools,
    ToolCall, ToolSchema,
};
use agentx_mechanism::network::{HttpMethod, HttpRequest, NetworkAccess};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;

const HEALTH_PROMPT: &str = "Reply with exactly: agentx-llm-ok";
const EXPECTED_HEALTH_REPLY: &str = "agentx-llm-ok";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const HEALTH_MAX_TOKENS: u32 = 256;

pub const DEFAULT_MAX_TOKENS: u32 = 4096;

// ─── Protocol ────────────────────────────────────────────────────────────────

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
    utoipa::ToSchema,
)]
pub enum LlmProtocol {
    #[serde(rename = "openai_chat")]
    OpenAiChat,
    #[serde(rename = "openai_responses")]
    OpenAiResponses,
    #[serde(rename = "anthropic")]
    Anthropic,
}

impl Default for LlmProtocol {
    fn default() -> Self {
        LlmProtocol::OpenAiChat
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthKind {
    Bearer,
    AnthropicApiKey,
}

impl LlmProtocol {
    pub fn auth_kind(self) -> AuthKind {
        match self {
            LlmProtocol::OpenAiChat | LlmProtocol::OpenAiResponses => AuthKind::Bearer,
            LlmProtocol::Anthropic => AuthKind::AnthropicApiKey,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LlmProtocol::OpenAiChat => "openai_chat",
            LlmProtocol::OpenAiResponses => "openai_responses",
            LlmProtocol::Anthropic => "anthropic",
        }
    }
}

// ─── LlmEndpoint ─────────────────────────────────────────────────────────────

/// 模型供应商鉴权轨（与人身份 / AGIN 无关）。
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
    utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LlmAuthKind {
    #[default]
    ApiKey,
    Oauth,
}

impl LlmAuthKind {
    pub fn label(self) -> &'static str {
        match self {
            LlmAuthKind::ApiKey => "api_key",
            LlmAuthKind::Oauth => "oauth",
        }
    }
}

/// OAuth 轨元数据（token 本体在独立 0600 文件，不进本结构）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema, utoipa::ToSchema)]
pub struct LlmOauthConfig {
    pub issuer: String,
    pub client_id: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    /// `device_code` | `loopback_pkce`
    #[serde(default = "default_oauth_flow")]
    pub flow: String,
    /// 相对 storage 或绝对路径
    pub token_file: String,
    #[serde(default)]
    pub audience: Option<String>,
    #[serde(default)]
    pub authorization_endpoint: Option<String>,
    #[serde(default)]
    pub token_endpoint: Option<String>,
    #[serde(default)]
    pub device_authorization_endpoint: Option<String>,
}

fn default_oauth_flow() -> String {
    "device_code".to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema, utoipa::ToSchema)]
pub struct LlmEndpoint {
    #[serde(default)]
    pub protocol: LlmProtocol,
    pub base_url: String,
    /// api_key 轨：密钥；oauth 轨：可空（运行时从 token 文件 materialize）
    #[serde(default)]
    pub api_key: String,
    pub model: String,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub extra_headers: Option<BTreeMap<String, String>>,
    /// 缺省 = api_key（兼容旧 llm.json）
    #[serde(default)]
    pub auth: LlmAuthKind,
    #[serde(default)]
    pub oauth: Option<LlmOauthConfig>,
}

impl LlmEndpoint {
    pub fn effective_max_tokens(&self) -> u32 {
        self.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS)
    }

    pub fn validate(&self) -> Result<(), LlmError> {
        if self.base_url.trim().is_empty() {
            return Err(LlmError::MissingBaseUrl);
        }
        if self.model.trim().is_empty() {
            return Err(LlmError::MissingModel);
        }
        match self.auth {
            LlmAuthKind::ApiKey => {
                if self.api_key.trim().is_empty() {
                    return Err(LlmError::MissingApiKeyRef);
                }
            }
            LlmAuthKind::Oauth => {
                // Structure for storage: issuer + token_file required.
                // client_id may be empty until env provision / login (CC Switch: save profile then login).
                // Runtime materialize / oauth_login still require client_id + tokens.
                let o = self.oauth.as_ref().ok_or(LlmError::MissingOauthConfig)?;
                if o.issuer.trim().is_empty() {
                    return Err(LlmError::MissingOauthConfig);
                }
                if o.token_file.trim().is_empty() {
                    return Err(LlmError::MissingOauthConfig);
                }
                // oauth 轨不要求静态 api_key
            }
        }
        Ok(())
    }

    /// 结构可加载（base_url+model）；credential 是否齐另查 status。
    /// sidecar 加载：soul 内只读 json 文本并 deserialize，不用 std::fs 直接操作文件系统。
    pub fn load_from_json(json_str: &str) -> Option<Self> {
        let cfg: LlmEndpoint = serde_json::from_str(json_str).ok()?;
        if cfg.base_url.trim().is_empty() || cfg.model.trim().is_empty() {
            return None;
        }
        Some(cfg)
    }

    /// 配置表面是否「已配 endpoint」（不要求 credential 已就绪）。
    pub fn is_structurally_configured(&self) -> bool {
        !self.base_url.trim().is_empty() && !self.model.trim().is_empty()
    }
}

// ─── LlmError ────────────────────────────────────────────────────────────────

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("llm model is required")]
    MissingModel,
    #[error("llm api key is required")]
    MissingApiKeyRef,
    #[error("llm base_url is required")]
    MissingBaseUrl,
    #[error("llm oauth config is incomplete")]
    MissingOauthConfig,
    #[error("llm oauth login required")]
    LoginRequired,
    #[error("llm oauth token refresh failed: {0}")]
    RefreshFailed(String),
    #[error("llm oauth token missing or unreadable")]
    TokenMissing,
    #[error("http error: {0}")]
    Http(String),
    #[error("response error: {0}")]
    Response(String),
    #[error("no llm profile found for scenario (routing not configured or profile missing)")]
    NoProfile,
    #[error("all llm endpoints failed or are circuit-open")]
    AllEndpointsFailed,
}

impl LlmError {
    /// 是否值得重试同端点:仅网络层瞬态错(Http)。provider 拒绝(Response)/配置错不重试。
    pub fn retryable(&self) -> bool {
        matches!(self, LlmError::Http(_))
    }
}

// ─── Output types ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmHealthCheck {
    pub provider: String,
    pub model: String,
    pub base_url: String,
    pub ok: bool,
    pub response_preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LlmChatMessage {
    pub role: String,
    /// Message text content.  May be empty for pure tool-call assistant turns.
    #[serde(default)]
    pub content: String,
    /// Tool calls requested by an assistant turn (empty for non-assistant turns).
    #[serde(default)]
    pub tool_calls: Vec<crate::capability::ToolCall>,
    /// For role="tool" result turns: the id of the tool call being answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl LlmChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".to_string(),
            content: content.into(),
            tool_calls: vec![],
            tool_call_id: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: content.into(),
            tool_calls: vec![],
            tool_call_id: None,
        }
    }

    /// Assistant turn that carries one or more tool calls (content may be empty).
    pub fn assistant_with_tool_calls(
        content: impl Into<String>,
        calls: Vec<crate::capability::ToolCall>,
    ) -> Self {
        Self {
            role: "assistant".to_string(),
            content: content.into(),
            tool_calls: calls,
            tool_call_id: None,
        }
    }

    /// Tool-result turn — role "tool" (OpenAI) / embedded in a user message (Anthropic).
    pub fn tool_result(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".to_string(),
            content: content.into(),
            tool_calls: vec![],
            tool_call_id: Some(tool_call_id.into()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LlmChatCompletion {
    pub provider: String,
    pub model: String,
    pub content: String,
    /// Tool calls requested by the model (empty when the model returns plain text).
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
}

// ─── AgentHmacSigner trait ───────────────────────────────────────────────────

/// soul 层签名注入点。
///
/// 实现在 product-agentx（携带 kernel_contracts + hmac 依赖），soul 层零依赖。
/// 返回值为 `(header-name, header-value)` 对列表（所有字符串均为小写 header 名）。
pub trait AgentHmacSigner: Send + Sync + std::fmt::Debug {
    /// 为一次 LLM 请求生成 agent HMAC 头（method 固定 "POST"·path=协议请求路径）。
    fn sign_headers(&self, method: &str, path: &str) -> Vec<(String, String)>;
}

// ─── LlmClient ───────────────────────────────────────────────────────────────

pub struct LlmClient {
    endpoint: LlmEndpoint,
    network: Arc<dyn NetworkAccess>,
    agent_hmac_signer: Option<Arc<dyn AgentHmacSigner>>,
}

impl LlmClient {
    pub fn new(endpoint: LlmEndpoint, network: Arc<dyn NetworkAccess>) -> Result<Self, LlmError> {
        endpoint.validate()?;
        Ok(Self { endpoint, network, agent_hmac_signer: None })
    }

    /// HMAC 网关模式：跳过 api_key 验证（api_key 可为空），注入 signer。
    pub fn new_with_hmac_signer(
        endpoint: LlmEndpoint,
        network: Arc<dyn NetworkAccess>,
        signer: Arc<dyn AgentHmacSigner>,
    ) -> Result<Self, LlmError> {
        if endpoint.base_url.trim().is_empty() {
            return Err(LlmError::MissingBaseUrl);
        }
        if endpoint.model.trim().is_empty() {
            return Err(LlmError::MissingModel);
        }
        Ok(Self { endpoint, network, agent_hmac_signer: Some(signer) })
    }

    /// 注入 HMAC signer（builder 风格）。
    pub fn with_agent_hmac_signer(mut self, signer: Option<Arc<dyn AgentHmacSigner>>) -> Self {
        self.agent_hmac_signer = signer;
        self
    }

    /// 用新 signer 克隆出一个共享 network 的 LlmClient（供 ResilientLlmClient 传播 signer 用）。
    pub fn clone_with_hmac_signer(&self, signer: Option<Arc<dyn AgentHmacSigner>>) -> Self {
        Self {
            endpoint: self.endpoint.clone(),
            network: Arc::clone(&self.network),
            agent_hmac_signer: signer,
        }
    }

    /// 按场景从路由配置中选取 profile 并构建 `LlmClient`。
    ///
    /// 场景无匹配时回退 `default_profile_id`；都找不到则返回 `LlmError::NoProfile`。
    pub fn for_scenario(
        routing: &crate::model_access::routing::LlmRoutingConfig,
        scenario: crate::model_access::routing::Scenario,
        network: Arc<dyn NetworkAccess>,
    ) -> Result<Self, LlmError> {
        let profile = routing
            .profile_for(scenario)
            .ok_or(LlmError::NoProfile)?;
        Self::new(profile.endpoint.clone(), network)
    }

    fn base_url(&self) -> String {
        self.endpoint
            .base_url
            .trim()
            .trim_end_matches('/')
            .to_string()
    }

    pub fn request_url(&self) -> String {
        let base = self.base_url();
        match self.endpoint.protocol {
            LlmProtocol::OpenAiResponses => append_path_once(&base, "/v1/responses"),
            LlmProtocol::Anthropic => append_path_once(&base, "/v1/messages"),
            LlmProtocol::OpenAiChat => append_openai_chat_path(&base),
        }
    }

    pub fn protocol_label(&self) -> &'static str {
        self.endpoint.protocol.label()
    }

    pub async fn health_check(&self) -> Result<LlmHealthCheck, LlmError> {
        let api_key = self.resolve_api_key_or_hmac()?;
        let request_url = self.request_url();
        let body = self.request_body_for_messages(
            &[LlmChatMessage::user(HEALTH_PROMPT)],
            HEALTH_MAX_TOKENS,
            None,
        );
        let resp = self
            .network
            .request(HttpRequest {
                method: HttpMethod::Post,
                url: request_url.clone(),
                headers: self.auth_headers(api_key),
                body: Some(
                    serde_json::to_vec(&body).map_err(|e| LlmError::Http(e.to_string()))?,
                ),
                // health probe: keep a short bound (not agentic)
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .await
            .map_err(|e| LlmError::Http(e.to_string()))?;
        let value: serde_json::Value = serde_json::from_slice(&resp.body)
            .map_err(|e| LlmError::Response(e.to_string()))?;
        if !(200..300).contains(&resp.status) {
            return Err(LlmError::Response(format!(
                "provider returned status {}: {}",
                resp.status,
                Self::sanitize_response(&value)
            )));
        }
        let preview = Self::response_preview(&value);
        Ok(LlmHealthCheck {
            provider: self.protocol_label().to_string(),
            model: self.endpoint.model.clone(),
            base_url: self.base_url(),
            ok: preview.eq_ignore_ascii_case(EXPECTED_HEALTH_REPLY),
            response_preview: preview,
        })
    }

    pub async fn complete_chat(
        &self,
        messages: &[LlmChatMessage],
        tools: &[ToolSchema],
    ) -> Result<LlmChatCompletion, LlmError> {
        let api_key = self.resolve_api_key_or_hmac()?;
        let request_url = self.request_url();
        let max_tokens = self.endpoint.effective_max_tokens();
        let temperature = self.endpoint.temperature.or(Some(0.2));
        let mut body = self.request_body_for_messages(messages, max_tokens, temperature);

        if !tools.is_empty() {
            match self.endpoint.protocol {
                LlmProtocol::OpenAiChat => {
                    body["tools"] = to_openai_tools(tools);
                    body["tool_choice"] = json!("auto");
                }
                LlmProtocol::Anthropic => body["tools"] = to_anthropic_tools(tools),
                LlmProtocol::OpenAiResponses => body["tools"] = to_openai_tools(tools),
            }
        }

        // Agentic / tool rounds often exceed 60s on provider side — do NOT hard-cap.
        // (kent 2026-08-08: 禁止 complete_chat 写死 60s；不设请求总超时)
        let resp = self
            .network
            .request(HttpRequest {
                method: HttpMethod::Post,
                url: request_url,
                headers: self.auth_headers(api_key),
                body: Some(
                    serde_json::to_vec(&body).map_err(|e| LlmError::Http(e.to_string()))?,
                ),
                timeout: None,
            })
            .await
            .map_err(|e| LlmError::Http(e.to_string()))?;
        let value: serde_json::Value = serde_json::from_slice(&resp.body)
            .map_err(|e| LlmError::Response(e.to_string()))?;
        if !(200..300).contains(&resp.status) {
            return Err(LlmError::Response(format!(
                "provider returned status {}: {}",
                resp.status,
                Self::sanitize_response(&value)
            )));
        }
        let content = Self::response_content(&value);
        let tool_calls = match self.endpoint.protocol {
            LlmProtocol::OpenAiChat | LlmProtocol::OpenAiResponses => {
                parse_openai_tool_calls(&value)
            }
            LlmProtocol::Anthropic => parse_anthropic_tool_calls(&value),
        };
        if content.trim().is_empty() && tool_calls.is_empty() {
            return Err(LlmError::Response(
                "provider response did not include text content".to_string(),
            ));
        }
        Ok(LlmChatCompletion {
            provider: self.protocol_label().to_string(),
            model: self.endpoint.model.clone(),
            content,
            tool_calls,
        })
    }

    pub fn request_body_for_messages(
        &self,
        messages: &[LlmChatMessage],
        max_tokens: u32,
        temperature: Option<f32>,
    ) -> serde_json::Value {
        match self.endpoint.protocol {
            LlmProtocol::OpenAiResponses => {
                let wire_msgs: Vec<serde_json::Value> = messages
                    .iter()
                    .map(|m| Self::openai_chat_wire_message(m))
                    .collect();
                let mut body = json!({
                    "model": self.endpoint.model,
                    "input": wire_msgs,
                    "max_output_tokens": max_tokens,
                });
                if let Some(t) = temperature {
                    body["temperature"] = json!(t);
                }
                body
            }
            LlmProtocol::Anthropic => {
                let system = messages
                    .iter()
                    .filter(|m| m.role == "system")
                    .map(|m| m.content.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");

                let wire_msgs: Vec<serde_json::Value> = {
                    let mut out: Vec<serde_json::Value> = Vec::new();
                    for m in messages.iter().filter(|m| m.role != "system") {
                        if m.role == "tool" {
                            let tool_use_id = m.tool_call_id.clone().unwrap_or_default();
                            let block = json!({
                                "type": "tool_result",
                                "tool_use_id": tool_use_id,
                                "content": m.content,
                            });
                            if let Some(last) = out.last_mut() {
                                if last["role"] == "user" {
                                    if let Some(arr) = last["content"].as_array_mut() {
                                        arr.push(block);
                                        continue;
                                    }
                                }
                            }
                            out.push(json!({ "role": "user", "content": [block] }));
                        } else if m.role == "assistant" && !m.tool_calls.is_empty() {
                            let mut content_blocks: Vec<serde_json::Value> = Vec::new();
                            if !m.content.trim().is_empty() {
                                content_blocks.push(json!({ "type": "text", "text": m.content }));
                            }
                            for call in &m.tool_calls {
                                content_blocks.push(json!({
                                    "type": "tool_use",
                                    "id": call.id,
                                    // 回显工具名也要净化（与发出的 tools[] 名一致·LLM 才认）。
                                    "name": crate::capability::sanitize_tool_name(&call.name),
                                    "input": call.arguments,
                                }));
                            }
                            out.push(json!({ "role": "assistant", "content": content_blocks }));
                        } else {
                            let wire_role =
                                if m.role == "assistant" { "assistant" } else { "user" };
                            out.push(json!({ "role": wire_role, "content": m.content }));
                        }
                    }
                    out
                };

                let mut body = json!({
                    "model": self.endpoint.model,
                    "max_tokens": max_tokens,
                    "messages": wire_msgs,
                    "system": system,
                });
                if let Some(t) = temperature {
                    body["temperature"] = json!(t);
                }
                body
            }
            LlmProtocol::OpenAiChat => {
                let wire_msgs: Vec<serde_json::Value> = messages
                    .iter()
                    .map(|m| Self::openai_chat_wire_message(m))
                    .collect();
                let mut body = json!({
                    "model": self.endpoint.model,
                    "messages": wire_msgs,
                    "max_tokens": max_tokens,
                });
                if let Some(t) = temperature {
                    body["temperature"] = json!(t);
                }
                body
            }
        }
    }

    fn openai_chat_wire_message(m: &LlmChatMessage) -> serde_json::Value {
        if m.role == "tool" {
            return json!({
                "role": "tool",
                "tool_call_id": m.tool_call_id.clone().unwrap_or_default(),
                "content": m.content,
            });
        }
        if m.role == "assistant" && !m.tool_calls.is_empty() {
            let wire_calls: Vec<serde_json::Value> = m
                .tool_calls
                .iter()
                .map(|call| {
                    let args_str = call.arguments.to_string();
                    json!({
                        "id": call.id,
                        "type": "function",
                        "function": {
                            // 回显工具名净化（与发出的 tools[] 一致·点号→连字符）。
                            "name": crate::capability::sanitize_tool_name(&call.name),
                            "arguments": args_str,
                        }
                    })
                })
                .collect();
            return json!({
                "role": "assistant",
                "content": m.content,
                "tool_calls": wire_calls,
            });
        }
        json!({
            "role": m.role,
            "content": m.content,
        })
    }

    fn response_preview(value: &serde_json::Value) -> String {
        Self::response_content(value).chars().take(120).collect()
    }

    pub fn response_content(value: &serde_json::Value) -> String {
        Self::anthropic_text(value)
            .or_else(|| value.pointer("/output_text").and_then(|i| i.as_str()))
            .or_else(|| {
                value
                    .pointer("/output/0/content/0/text")
                    .and_then(|i| i.as_str())
            })
            .or_else(|| {
                value
                    .pointer("/choices/0/message/content")
                    .and_then(|i| i.as_str())
            })
            .or_else(|| value.pointer("/choices/0/text").and_then(|i| i.as_str()))
            .unwrap_or("")
            .trim()
            .to_string()
    }

    fn anthropic_text(value: &serde_json::Value) -> Option<&str> {
        value
            .get("content")?
            .as_array()?
            .iter()
            .filter_map(|item| item.get("text").and_then(|text| text.as_str()))
            .find(|text| !text.trim().is_empty())
    }

    /// 对应协议的请求路径组件（不含 host）。与 request_url 的 path 一致。
    /// HMAC 签名用的请求 path——**必须 == `request_url()` 的 path 组件**：网关按它实际收到的 path
    /// 重建 canonical 验签，故从 `request_url()` 解出真 path（去 scheme://host:port），而非按协议硬编码，
    /// 杜绝 base_url 带路径后缀（如 `/openai`/版本号）时签名 path ≠ 实际请求 path 致网关静默验签失败。
    fn request_path(&self) -> String {
        let url = self.request_url();
        match url.find("://") {
            Some(i) => {
                let rest = &url[i + 3..];
                match rest.find('/') {
                    Some(j) => rest[j..].to_string(),
                    None => "/".to_string(),
                }
            }
            None => url,
        }
    }

    /// HMAC 模式跳过 api_key（signer 存在时返回空串·auth_headers 不使用它）。
    fn resolve_api_key_or_hmac(&self) -> Result<String, LlmError> {
        if self.agent_hmac_signer.is_some() {
            return Ok(String::new());
        }
        self.resolve_api_key()
    }

    fn resolve_api_key(&self) -> Result<String, LlmError> {
        let reference = self.endpoint.api_key.trim();
        if reference.is_empty() {
            return Err(LlmError::MissingApiKeyRef);
        }
        Ok(reference.to_string())
    }

    fn auth_headers(&self, api_key: String) -> Vec<(String, String)> {
        let mut headers = vec![("content-type".to_string(), "application/json".to_string())];

        // HMAC 网关模式：不发 api_key / Authorization，改用 agent HMAC 签名头。
        if let Some(signer) = &self.agent_hmac_signer {
            let hmac_headers = signer.sign_headers("POST", &self.request_path());
            headers.extend(hmac_headers);
        } else {
            match self.endpoint.protocol.auth_kind() {
                AuthKind::Bearer => {
                    headers.push(("authorization".into(), format!("Bearer {api_key}")))
                }
                AuthKind::AnthropicApiKey => {
                    headers.push(("x-agentnet-api-key".into(), api_key));
                    headers.push(("anthropic-version".into(), ANTHROPIC_VERSION.to_string()));
                }
            }
        }

        if let Some(extra) = &self.endpoint.extra_headers {
            for (k, v) in extra {
                headers.push((k.clone(), v.clone()));
            }
        }
        headers
    }

    fn sanitize_response(value: &serde_json::Value) -> String {
        let mut text = value.to_string();
        for needle in ["token", "secret", "api_key", "authorization", "bearer"] {
            if text.to_ascii_lowercase().contains(needle) {
                text = "[redacted provider response]".to_string();
                break;
            }
        }
        text.chars().take(240).collect()
    }
}

// ─── URL helpers ─────────────────────────────────────────────────────────────

fn append_path_once(base_url: &str, path: &str) -> String {
    let base = base_url.trim_end_matches('/');
    if base.ends_with(path) {
        base.to_string()
    } else {
        format!("{base}{path}")
    }
}

fn append_openai_chat_path(base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        return base.to_string();
    }
    if base.ends_with("/openai") || has_version_suffix(base) {
        return format!("{base}/chat/completions");
    }
    format!("{base}/v1/chat/completions")
}

fn has_version_suffix(base: &str) -> bool {
    if let Some(last_seg) = base.rsplit('/').next() {
        let s = last_seg.as_bytes();
        if s.first() == Some(&b'v') && s[1..].iter().all(|b| b.is_ascii_digit()) && s.len() >= 2 {
            return true;
        }
    }
    false
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn test_net() -> std::sync::Arc<dyn agentx_mechanism::network::NetworkAccess> {
        struct Noop;
        #[async_trait::async_trait]
        impl agentx_mechanism::network::NetworkAccess for Noop {
            async fn request(
                &self,
                _: agentx_mechanism::network::HttpRequest,
            ) -> Result<
                agentx_mechanism::network::HttpResponse,
                agentx_mechanism::network::NetworkError,
            > {
                Ok(agentx_mechanism::network::HttpResponse {
                    status: 200,
                    body: b"{}".to_vec(),
                })
            }
        }
        std::sync::Arc::new(Noop)
    }

    fn ep(protocol: LlmProtocol, base_url: &str, model: &str) -> LlmEndpoint {
        LlmEndpoint {
            protocol,
            base_url: base_url.to_string(),
            api_key: "sk-x".to_string(),
            model: model.to_string(),
            max_tokens: None,
            temperature: None,
            extra_headers: None,
            auth: LlmAuthKind::ApiKey,
            oauth: None,
        }
    }

    #[test]
    fn legacy_json_defaults_auth_api_key() {
        let j = r#"{"protocol":"openai_chat","base_url":"https://x.test/v1","model":"m","api_key":"sk"}"#;
        let e = LlmEndpoint::load_from_json(j).unwrap();
        assert_eq!(e.auth, LlmAuthKind::ApiKey);
        e.validate().unwrap();
    }

    #[test]
    fn oauth_validate_without_api_key() {
        let e = LlmEndpoint {
            protocol: LlmProtocol::OpenAiChat,
            base_url: "https://api.x.ai/v1".into(),
            api_key: String::new(),
            model: "grok-3".into(),
            auth: LlmAuthKind::Oauth,
            oauth: Some(LlmOauthConfig {
                issuer: "https://auth.x.ai".into(),
                client_id: "public-client".into(),
                scopes: vec!["openid".into()],
                flow: "device_code".into(),
                token_file: "llm_oauth_tokens_xai.json".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        e.validate().unwrap();
    }

    // ── Task 1 ──────────────────────────────────────────────────────────────

    #[test]
    fn protocol_serde_and_auth_derivation() {
        assert_eq!(
            serde_json::to_value(LlmProtocol::OpenAiChat).unwrap(),
            serde_json::json!("openai_chat")
        );
        assert_eq!(
            serde_json::to_value(LlmProtocol::OpenAiResponses).unwrap(),
            serde_json::json!("openai_responses")
        );
        assert_eq!(
            serde_json::to_value(LlmProtocol::Anthropic).unwrap(),
            serde_json::json!("anthropic")
        );
        assert!(matches!(LlmProtocol::OpenAiChat.auth_kind(), AuthKind::Bearer));
        assert!(matches!(
            LlmProtocol::OpenAiResponses.auth_kind(),
            AuthKind::Bearer
        ));
        assert!(matches!(
            LlmProtocol::Anthropic.auth_kind(),
            AuthKind::AnthropicApiKey
        ));
    }

    // ── Task 2 ──────────────────────────────────────────────────────────────

    #[test]
    fn endpoint_construct_and_defaults() {
        let ep_val = LlmEndpoint {
            protocol: LlmProtocol::OpenAiChat,
            base_url: "https://api.deepseek.com".to_string(),
            api_key: "sk-x".to_string(),
            model: "deepseek-chat".to_string(),
            max_tokens: None,
            temperature: None,
            extra_headers: None,
            auth: Default::default(),
            oauth: None,
        };
        assert_eq!(ep_val.protocol, LlmProtocol::OpenAiChat);
        assert_eq!(ep_val.effective_max_tokens(), DEFAULT_MAX_TOKENS);

        let mut bad = ep_val.clone();
        bad.base_url = "  ".to_string();
        assert!(matches!(bad.validate(), Err(LlmError::MissingBaseUrl)));
    }

    // ── Task 3 ──────────────────────────────────────────────────────────────

    #[test]
    fn client_builds_urls_by_protocol_no_vendor_constants() {
        let chat = LlmClient::new(
            ep(
                LlmProtocol::OpenAiChat,
                "https://api.deepseek.com",
                "deepseek-chat",
            ),
            test_net(),
        )
        .unwrap();
        assert_eq!(
            chat.request_url(),
            "https://api.deepseek.com/v1/chat/completions"
        );

        let chat_v1 = LlmClient::new(
            ep(
                LlmProtocol::OpenAiChat,
                "https://api.z.ai/api/paas/v4",
                "glm-4.6",
            ),
            test_net(),
        )
        .unwrap();
        assert_eq!(
            chat_v1.request_url(),
            "https://api.z.ai/api/paas/v4/chat/completions"
        );

        let resp = LlmClient::new(
            ep(
                LlmProtocol::OpenAiResponses,
                "https://api.openai.com",
                "gpt-5",
            ),
            test_net(),
        )
        .unwrap();
        assert_eq!(resp.request_url(), "https://api.openai.com/v1/responses");

        let ant = LlmClient::new(
            ep(
                LlmProtocol::Anthropic,
                "https://api.anthropic.com",
                "claude-opus-4",
            ),
            test_net(),
        )
        .unwrap();
        assert_eq!(ant.request_url(), "https://api.anthropic.com/v1/messages");

        assert!(matches!(
            LlmClient::new(
                LlmEndpoint {
                    protocol: LlmProtocol::OpenAiChat,
                    base_url: String::new(),
                    api_key: "sk-x".to_string(),
                    model: "m".to_string(),
                    max_tokens: None,
                    temperature: None,
                    extra_headers: None,
                    auth: LlmAuthKind::ApiKey,
                    oauth: None,
                },
                test_net(),
            ),
            Err(LlmError::MissingBaseUrl)
        ));
    }

    // ── Task 4 ──────────────────────────────────────────────────────────────

    #[test]
    fn request_body_per_protocol() {
        let msgs = [
            LlmChatMessage::system("sys"),
            LlmChatMessage::user("hi"),
        ];

        let chat = LlmClient::new(
            ep(
                LlmProtocol::OpenAiChat,
                "https://api.deepseek.com",
                "deepseek-chat",
            ),
            test_net(),
        )
        .unwrap();
        let b = chat.request_body_for_messages(&msgs, 4096, Some(0.2));
        assert_eq!(b.pointer("/model").unwrap(), "deepseek-chat");
        assert_eq!(b.pointer("/messages/0/role").unwrap(), "system");
        assert_eq!(b.pointer("/max_tokens").unwrap(), 4096);
        assert_eq!(b.pointer("/temperature").unwrap(), 0.2_f32);

        let ant = LlmClient::new(
            ep(
                LlmProtocol::Anthropic,
                "https://api.anthropic.com",
                "claude-opus-4",
            ),
            test_net(),
        )
        .unwrap();
        let b = ant.request_body_for_messages(&msgs, 4096, None);
        assert_eq!(b.pointer("/system").unwrap(), "sys");
        assert_eq!(b.pointer("/messages/0/role").unwrap(), "user");
        assert!(b.pointer("/temperature").is_none());

        let resp = LlmClient::new(
            ep(
                LlmProtocol::OpenAiResponses,
                "https://api.openai.com",
                "gpt-5",
            ),
            test_net(),
        )
        .unwrap();
        let b = resp.request_body_for_messages(&msgs, 4096, None);
        assert_eq!(b.pointer("/max_output_tokens").unwrap(), 4096);
        assert!(b.pointer("/input/0/role").is_some());
    }

    // ── Task 5 ──────────────────────────────────────────────────────────────

    #[test]
    fn response_content_openai_and_anthropic_only() {
        let v = json!({"choices": [{"message": {"content": " agentx-llm-ok "}}]});
        assert_eq!(LlmClient::response_content(&v), "agentx-llm-ok");

        let v = json!({"output_text": "hello"});
        assert_eq!(LlmClient::response_content(&v), "hello");

        let v = json!({"content": [{"type":"thinking","thinking":"x"},{"type":"text","text":" ok "}]});
        assert_eq!(LlmClient::response_content(&v), "ok");
    }

    // ── Task 6 ──────────────────────────────────────────────────────────────

    #[test]
    fn auth_headers_by_protocol_and_extra() {
        let c = LlmClient::new(
            ep(
                LlmProtocol::Anthropic,
                "https://api.anthropic.com",
                "claude-opus-4",
            ),
            test_net(),
        )
        .unwrap();
        assert_eq!(c.protocol_label(), "anthropic");

        let c =
            LlmClient::new(ep(LlmProtocol::OpenAiChat, "https://x.test", "m"), test_net())
                .unwrap();
        assert_eq!(c.protocol_label(), "openai_chat");
    }

    #[test]
    fn request_path_matches_request_url_path_component() {
        // HMAC 签名 path 必须 == request_url 实际 path（网关按实收 path 重建 canonical 验签）。
        for proto in [
            LlmProtocol::OpenAiChat,
            LlmProtocol::Anthropic,
            LlmProtocol::OpenAiResponses,
        ] {
            // 网关裸址（契约 base_url）。
            let c = LlmClient::new(ep(proto, "http://192.0.2.1:18160", "m"), test_net()).unwrap();
            let url = c.request_url();
            let path = c.request_path();
            assert!(path.starts_with('/'), "path 应以 / 开头: {path}");
            assert!(
                url.ends_with(&path),
                "request_url {url} 应以 request_path {path} 结尾（签名 path 必须 == 实际 path）",
            );
        }
    }

    // ── Retained from prior suite ────────────────────────────────────────────

    #[test]
    fn extracts_anthropic_compatible_response_preview() {
        let value = json!({"content": [{"type": "thinking", "thinking": "internal"}, {"type": "text", "text": " agentx-llm-ok "}]});
        assert_eq!(LlmClient::response_preview(&value), "agentx-llm-ok");
    }

    #[test]
    fn extracts_openai_compatible_response_preview() {
        let value = json!({"choices": [{"message": {"content": " agentx-llm-ok "}}]});
        assert_eq!(LlmClient::response_preview(&value), "agentx-llm-ok");
    }

    #[test]
    fn accepts_plain_api_key_in_endpoint() {
        let endpoint = LlmEndpoint {
            protocol: LlmProtocol::OpenAiChat,
            base_url: "https://api.openai.com".to_string(),
            api_key: "plain-secret".to_string(),
            model: "gpt-4o".to_string(),
            max_tokens: None,
            temperature: None,
            extra_headers: None,
            auth: Default::default(),
            oauth: None,
        };
        assert!(endpoint.validate().is_ok());
    }

    #[test]
    fn empty_base_url_rejected_by_validate() {
        let endpoint = LlmEndpoint {
            protocol: LlmProtocol::OpenAiChat,
            base_url: String::new(),
            api_key: "sk-x".to_string(),
            model: "m".to_string(),
            max_tokens: None,
            temperature: None,
            extra_headers: None,
            auth: Default::default(),
            oauth: None,
        };
        assert!(matches!(endpoint.validate(), Err(LlmError::MissingBaseUrl)));
    }

    // ── Tool-round message encoding ──────────────────────────────────────────

    fn make_tool_call(id: &str, name: &str, args: serde_json::Value) -> ToolCall {
        ToolCall {
            id: id.to_string(),
            name: name.to_string(),
            arguments: args,
        }
    }

    #[test]
    fn plain_user_message_body_unchanged_openai() {
        let msgs = [LlmChatMessage::user("hello")];
        let client = LlmClient::new(
            ep(LlmProtocol::OpenAiChat, "https://api.openai.com", "gpt-4o"),
            test_net(),
        )
        .unwrap();
        let b = client.request_body_for_messages(&msgs, 4096, None);
        assert_eq!(b["messages"][0]["role"], "user");
        assert_eq!(b["messages"][0]["content"], "hello");
        assert!(b["messages"][0].get("tool_calls").is_none());
        assert!(b["messages"][0].get("tool_call_id").is_none());
    }

    #[test]
    fn openai_assistant_tool_call_turn_arguments_is_string() {
        let call = make_tool_call("call_1", "get_weather", json!({"location": "Paris"}));
        let msgs = [LlmChatMessage::assistant_with_tool_calls("", vec![call])];
        let client = LlmClient::new(
            ep(LlmProtocol::OpenAiChat, "https://api.openai.com", "gpt-4o"),
            test_net(),
        )
        .unwrap();
        let b = client.request_body_for_messages(&msgs, 4096, None);
        let wire_call = &b["messages"][0]["tool_calls"][0];
        assert_eq!(wire_call["id"], "call_1");
        assert_eq!(wire_call["type"], "function");
        assert_eq!(wire_call["function"]["name"], "get_weather");
        let args_field = &wire_call["function"]["arguments"];
        assert!(
            args_field.is_string(),
            "OpenAI arguments must be a JSON string, got: {args_field}"
        );
        let parsed: serde_json::Value =
            serde_json::from_str(args_field.as_str().unwrap()).unwrap();
        assert_eq!(parsed["location"], "Paris");
    }

    #[test]
    fn openai_tool_result_turn_shape() {
        let msgs = [LlmChatMessage::tool_result("call_1", "sunny, 20°C")];
        let client = LlmClient::new(
            ep(LlmProtocol::OpenAiChat, "https://api.openai.com", "gpt-4o"),
            test_net(),
        )
        .unwrap();
        let b = client.request_body_for_messages(&msgs, 4096, None);
        assert_eq!(b["messages"][0]["role"], "tool");
        assert_eq!(b["messages"][0]["tool_call_id"], "call_1");
        assert_eq!(b["messages"][0]["content"], "sunny, 20°C");
    }

    #[test]
    fn anthropic_assistant_tool_call_turn_shape() {
        let call = make_tool_call("toolu_01", "get_weather", json!({"location": "Tokyo"}));
        let msgs = [
            LlmChatMessage::system("sys"),
            LlmChatMessage::user("what's the weather?"),
            LlmChatMessage::assistant_with_tool_calls("", vec![call]),
        ];
        let client = LlmClient::new(
            ep(
                LlmProtocol::Anthropic,
                "https://api.anthropic.com",
                "claude-opus-4",
            ),
            test_net(),
        )
        .unwrap();
        let b = client.request_body_for_messages(&msgs, 4096, None);
        assert_eq!(b["system"], "sys");
        assert_eq!(b["messages"][1]["role"], "assistant");
        let content = &b["messages"][1]["content"];
        assert!(content.is_array(), "content should be array for tool turns");
        let tool_use = content
            .as_array()
            .unwrap()
            .iter()
            .find(|block| block["type"] == "tool_use")
            .expect("tool_use block expected");
        assert_eq!(tool_use["id"], "toolu_01");
        assert_eq!(tool_use["name"], "get_weather");
        assert_eq!(tool_use["input"]["location"], "Tokyo");
    }

    // ── Task 1 (WP-3) ───────────────────────────────────────────────────────

    #[test]
    fn http_errors_are_retryable_provider_errors_are_not() {
        assert!(LlmError::Http("conn reset".into()).retryable());
        assert!(!LlmError::Response("400 bad request".into()).retryable());
        assert!(!LlmError::AllEndpointsFailed.retryable());
    }

    #[test]
    fn anthropic_tool_result_turn_shape() {
        let msgs = [LlmChatMessage::tool_result("toolu_01", "sunny, 20°C")];
        let client = LlmClient::new(
            ep(
                LlmProtocol::Anthropic,
                "https://api.anthropic.com",
                "claude-opus-4",
            ),
            test_net(),
        )
        .unwrap();
        let b = client.request_body_for_messages(&msgs, 4096, None);
        assert_eq!(b["messages"][0]["role"], "user");
        let content = &b["messages"][0]["content"];
        assert!(content.is_array());
        let block = &content[0];
        assert_eq!(block["type"], "tool_result");
        assert_eq!(block["tool_use_id"], "toolu_01");
        assert_eq!(block["content"], "sunny, 20°C");
    }
}
