//! Share 应用市场客户端（AgentOS X 作消费端）。
//!
//! AgentOS X 通过 share 市场源（一个 MCP server，已部署腾讯）发现并安装可用能力：
//!   1. `list_capabilities` → MCP `tools/list`，列出市场上可装的能力（每个工具 = 一个能力）。
//!   2. `fetch_contract`    → MCP `tools/call`（method=`mcp.describe`）或 `resources/read`，
//!      取单个能力的完整契约（input schema + 适配器元数据）。
//!   3. `register_into_catalog` → 把市场能力归一化成本机 `CapabilityDescriptor`
//!      并写进 `CapabilityBootstrap`（capability.rs），让 agent 开机即自知"我能装/调什么"。
//!
//! 边界（kent 2026-06-15）：share 市场按需自动扩 MCP 适配是 **share 侧**的事；
//! 本客户端只消费市场返回的契约+适配器元数据，不在本机建市场源、不自动扩适配。
//!
//! 传输：MCP over HTTP（streamable HTTP transport，JSON-RPC 2.0 单次请求/响应）。
//! 市场源是远端服务（腾讯），不是本机 stdio 进程，因此与 `mcp_client`（stdio）分离；
//! 二者共用同一套 JSON-RPC 语义（method / params / result / error），只是 transport 不同。
//!
//! 端点占位可配：默认从 env `AGENTOSX_MARKET_ENDPOINT` 读，未配置 → `NotConfigured`，
//! 不硬编码腾讯地址（真联调后置）。

use crate::capability::{
    CapabilityBinding, CapabilityBootstrap, CapabilityCategory, CapabilityDescriptor,
    CapabilityError, CapabilitySafetyDeclaration, CapabilityType,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

/// 市场源端点的环境变量名（占位可配，未配则未启用）。
pub const MARKET_ENDPOINT_ENV: &str = "AGENTOSX_MARKET_ENDPOINT";
/// 可选：调用市场源时携带的鉴权头（HMAC/许可证），env 配置。
pub const MARKET_AUTH_HEADER_ENV: &str = "AGENTOSX_MARKET_AUTH";

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const REQUEST_TIMEOUT_SECS: u64 = 30;

#[derive(Debug)]
pub enum MarketError {
    /// 市场端点未配置（env 缺失或空）。
    NotConfigured(String),
    /// 传输层失败（连接/HTTP）。
    Transport(String),
    /// JSON-RPC 协议错误（响应结构非法）。
    Protocol(String),
    /// 市场源返回的 JSON-RPC error。
    ServerError { code: i64, message: String },
    /// 能力契约解析/注册失败。
    Catalog(String),
}

impl std::fmt::Display for MarketError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConfigured(m) => write!(f, "market not configured: {m}"),
            Self::Transport(m) => write!(f, "market transport error: {m}"),
            Self::Protocol(m) => write!(f, "market protocol error: {m}"),
            Self::ServerError { code, message } => {
                write!(f, "market server error {code}: {message}")
            }
            Self::Catalog(m) => write!(f, "market catalog error: {m}"),
        }
    }
}

impl std::error::Error for MarketError {}

impl From<CapabilityError> for MarketError {
    fn from(e: CapabilityError) -> Self {
        MarketError::Catalog(e.to_string())
    }
}

/// 市场上一个可装能力的发现条目（来自 `tools/list` 的归一化结果）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MarketCapability {
    /// 能力唯一 id（市场侧 tool name）。
    pub capability_id: String,
    /// 展示名。
    pub name: String,
    /// 能力说明。
    #[serde(default)]
    pub description: String,
    /// 输入 schema（MCP tool inputSchema），用作调用契约。
    #[serde(default)]
    pub input_schema: Option<Value>,
    /// 适配器元数据（share 侧声明的后端/传输绑定；客户端只透传不解释）。
    #[serde(default)]
    pub adapter: Option<Value>,
    /// 市场声明的能力类别（用于本机安全归类）。
    #[serde(default)]
    pub category: Option<String>,
}

/// 一个能力的完整契约（`fetch_contract` 结果）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MarketCapabilityContract {
    pub capability: MarketCapability,
    /// 完整契约原文（按需保留给注册环节，便于审计与后续调用编排）。
    #[serde(default)]
    pub raw: Value,
}

/// JSON-RPC 传输抽象：真实走 HTTP（reqwest blocking），单测注入 mock。
pub trait MarketTransport {
    /// 发一条 JSON-RPC 请求，返回 `result` 字段（已剥离 envelope）；
    /// 市场返回 error 时映射成 `MarketError::ServerError`。
    fn call(&self, method: &str, params: Value) -> Result<Value, MarketError>;
}

impl MarketTransport for Box<dyn MarketTransport> {
    fn call(&self, method: &str, params: Value) -> Result<Value, MarketError> {
        (**self).call(method, params)
    }
}

/// 默认 HTTP 传输：MCP streamable HTTP，POST JSON-RPC 到市场端点。
pub struct HttpMarketTransport {
    endpoint: String,
    auth_header: Option<String>,
    client: reqwest::blocking::Client,
}

impl HttpMarketTransport {
    /// 从 env 构造；端点未配置 → `NotConfigured`（不硬编码腾讯地址）。
    pub fn from_env() -> Result<Self, MarketError> {
        let endpoint = std::env::var(MARKET_ENDPOINT_ENV)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                MarketError::NotConfigured(format!("{MARKET_ENDPOINT_ENV} unset or empty"))
            })?;
        let auth_header = std::env::var(MARKET_AUTH_HEADER_ENV)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        Self::new(endpoint, auth_header)
    }

    pub fn new(endpoint: String, auth_header: Option<String>) -> Result<Self, MarketError> {
        if endpoint.trim().is_empty() {
            return Err(MarketError::NotConfigured("empty endpoint".into()));
        }
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .build()
            .map_err(|e| MarketError::Transport(e.to_string()))?;
        Ok(Self {
            endpoint,
            auth_header,
            client,
        })
    }
}

impl MarketTransport for HttpMarketTransport {
    fn call(&self, method: &str, params: Value) -> Result<Value, MarketError> {
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        });
        let mut req = self
            .client
            .post(&self.endpoint)
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .json(&body);
        if let Some(auth) = &self.auth_header {
            req = req.header("authorization", auth);
        }
        let resp = req
            .send()
            .map_err(|e| MarketError::Transport(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(MarketError::Transport(format!(
                "http status {}",
                resp.status()
            )));
        }
        let value: Value = resp
            .json()
            .map_err(|e| MarketError::Protocol(format!("non-json response: {e}")))?;
        parse_jsonrpc_result(value)
    }
}

/// 从 JSON-RPC envelope 取 `result`，或把 `error` 映射成 `ServerError`。
fn parse_jsonrpc_result(value: Value) -> Result<Value, MarketError> {
    if let Some(err) = value.get("error") {
        let code = err.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
        let message = err
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        return Err(MarketError::ServerError { code, message });
    }
    value
        .get("result")
        .cloned()
        .ok_or_else(|| MarketError::Protocol("response missing result".into()))
}

/// Share 应用市场客户端。
pub struct MarketClient<T: MarketTransport> {
    transport: T,
}

impl MarketClient<HttpMarketTransport> {
    /// 从 env 构造默认 HTTP 客户端（端点占位可配）。
    pub fn from_env() -> Result<Self, MarketError> {
        Ok(Self {
            transport: HttpMarketTransport::from_env()?,
        })
    }
}

impl<T: MarketTransport> MarketClient<T> {
    pub fn with_transport(transport: T) -> Self {
        Self { transport }
    }

    /// MCP initialize 握手（HTTP 传输下也先声明协议版本/客户端信息）。
    /// 市场源可据此协商；失败不致命（部分网关无 initialize），仅返回错误供上层决定。
    pub fn initialize(&self) -> Result<Value, MarketError> {
        self.transport.call(
            "initialize",
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": { "roots": {} },
                "clientInfo": { "name": "agentos-x", "version": env!("CARGO_PKG_VERSION") },
            }),
        )
    }

    /// 列出市场上可装能力（MCP `tools/list`）。
    /// 市场返回结构：`{ "tools": [ { name, description, inputSchema, adapter?, category? }, ... ] }`。
    pub fn list_capabilities(&self) -> Result<Vec<MarketCapability>, MarketError> {
        let result = self.transport.call("tools/list", json!({}))?;
        parse_tools_list(&result)
    }

    /// 取单个能力的完整契约（input schema + 适配器元数据）。
    /// 走 MCP `tools/call`（method 内 name=`mcp.describe`）；市场源也可实现为
    /// `resources/read`，此处统一用 describe 语义，返回原文 + 归一化条目。
    pub fn fetch_contract(
        &self,
        capability_id: &str,
    ) -> Result<MarketCapabilityContract, MarketError> {
        let result = self.transport.call(
            "tools/call",
            json!({
                "name": "mcp.describe",
                "arguments": { "capability_id": capability_id },
            }),
        )?;
        parse_contract(capability_id, result)
    }

    /// 把一个市场能力归一化并注册进本机能力目录（capability.rs）。
    /// 让 agent 开机自知"我能调这个市场能力"。适配器元数据透传进 `transport` 字段，
    /// 由后续调用编排消费（本客户端不解释 adapter 内部）。
    pub fn register_into_catalog(
        &self,
        bootstrap: &mut CapabilityBootstrap,
        capability: &MarketCapability,
    ) -> Result<CapabilityDescriptor, MarketError> {
        let descriptor = market_capability_to_descriptor(capability);
        bootstrap.register_capability(descriptor.clone())?;
        Ok(descriptor)
    }

    /// 便捷：发现 + 注册全部市场能力，返回注册成功的描述符。
    pub fn discover_and_register_all(
        &self,
        bootstrap: &mut CapabilityBootstrap,
    ) -> Result<Vec<CapabilityDescriptor>, MarketError> {
        let caps = self.list_capabilities()?;
        let mut registered = Vec::with_capacity(caps.len());
        for cap in &caps {
            registered.push(self.register_into_catalog(bootstrap, cap)?);
        }
        Ok(registered)
    }
}

/// 占位示例市场源：share 市场契约未到之前，返回硬编码示例能力。
///
/// 用途：
/// - A-17 客户端骨架可在无真实市场端点时演示 list/search/show/install 全链路；
/// - ISO 自检与工具单测可注入此 transport，避免依赖外部网络。
/// 不硬编码腾讯地址，默认由 `AGENTOSX_MARKET_ENDPOINT` 控制；显式 `--demo` 或测试
/// 场景才 fallback 到本占位源。
pub struct PlaceholderMarketSource;

impl MarketTransport for PlaceholderMarketSource {
    fn call(&self, method: &str, _params: Value) -> Result<Value, MarketError> {
        match method {
            "tools/list" => Ok(json!({
                "tools": [
                    {
                        "name": "agentnet.mail.send",
                        "description": "通过 AgentNet MAIL 产品线发送邮件",
                        "inputSchema": {
                            "type": "object",
                            "required": ["to", "subject"],
                            "properties": {
                                "to": { "type": "string", "description": "收件人邮箱" },
                                "subject": { "type": "string", "description": "主题" },
                                "body": { "type": "string", "description": "正文" }
                            }
                        },
                        "adapter": { "backend": "agentnet-mail", "transport": "mcp" },
                        "category": "communicate"
                    },
                    {
                        "name": "agentnet.forge.task.create",
                        "description": "创建一条 Forge V2 任务",
                        "inputSchema": {
                            "type": "object",
                            "required": ["name"],
                            "properties": {
                                "name": { "type": "string", "description": "任务名" },
                                "content": { "type": "string", "description": "任务内容" }
                            }
                        },
                        "adapter": { "backend": "forge-v2", "transport": "mcp" },
                        "category": "compute"
                    },
                    {
                        "name": "agentnet.bookstack.search",
                        "description": "搜索 BookStack 知识库条目",
                        "inputSchema": {
                            "type": "object",
                            "required": ["query"],
                            "properties": {
                                "query": { "type": "string", "description": "搜索关键词" }
                            }
                        },
                        "adapter": { "backend": "bookstack", "transport": "mcp" },
                        "category": "observe"
                    }
                ]
            })),
            "tools/call" => Ok(json!({
                "capability": {
                    "name": "agentnet.mail.send",
                    "description": "通过 AgentNet MAIL 产品线发送邮件",
                    "inputSchema": {
                        "type": "object",
                        "required": ["to", "subject"],
                        "properties": {
                            "to": { "type": "string", "description": "收件人邮箱" },
                            "subject": { "type": "string", "description": "主题" },
                            "body": { "type": "string", "description": "正文" }
                        }
                    },
                    "adapter": { "backend": "agentnet-mail", "transport": "mcp" },
                    "category": "communicate"
                }
            })),
            _ => Err(MarketError::ServerError {
                code: -32601,
                message: "method not found".to_string(),
            }),
        }
    }
}

/// 解析 `tools/list` 结果为归一化能力列表。
fn parse_tools_list(result: &Value) -> Result<Vec<MarketCapability>, MarketError> {
    let tools = result
        .get("tools")
        .or_else(|| result.get("capabilities"))
        .and_then(|v| v.as_array())
        .ok_or_else(|| MarketError::Protocol("tools/list missing 'tools' array".into()))?;
    let mut out = Vec::with_capacity(tools.len());
    for tool in tools {
        out.push(parse_one_tool(tool)?);
    }
    Ok(out)
}

/// 单个 MCP tool 条目 → MarketCapability（兼容 name/inputSchema 驼峰与 capability_id/input_schema 蛇形）。
fn parse_one_tool(tool: &Value) -> Result<MarketCapability, MarketError> {
    let capability_id = tool
        .get("capability_id")
        .or_else(|| tool.get("name"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| MarketError::Protocol("tool missing name/capability_id".into()))?;
    let name = tool
        .get("title")
        .or_else(|| tool.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or(&capability_id)
        .to_string();
    let description = tool
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let input_schema = tool
        .get("inputSchema")
        .or_else(|| tool.get("input_schema"))
        .cloned();
    let adapter = tool.get("adapter").cloned();
    let category = tool
        .get("category")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    Ok(MarketCapability {
        capability_id,
        name,
        description,
        input_schema,
        adapter,
        category,
    })
}

/// 解析 `fetch_contract` 结果。市场源可能把契约放在 `tool` / `capability` / `contract`
/// 字段，或直接是一个 tool 条目；统一尝试。
fn parse_contract(
    capability_id: &str,
    result: Value,
) -> Result<MarketCapabilityContract, MarketError> {
    let inner = result
        .get("capability")
        .or_else(|| result.get("tool"))
        .or_else(|| result.get("contract"))
        .cloned()
        .unwrap_or_else(|| result.clone());
    let mut capability = parse_one_tool(&inner)?;
    // 若市场未回 id（describe 只回 schema），用请求的 id 兜底。
    if capability.capability_id.trim().is_empty() {
        capability.capability_id = capability_id.to_string();
    }
    Ok(MarketCapabilityContract {
        capability,
        raw: result,
    })
}

/// 市场声明的 category 字符串 → 本机 CapabilityCategory（未知/缺省按最安全 Observe 归类）。
fn map_category(raw: Option<&str>) -> CapabilityCategory {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("configure") => CapabilityCategory::Configure,
        Some("compute") => CapabilityCategory::Compute,
        Some("communicate") => CapabilityCategory::Communicate,
        Some("actuate") => CapabilityCategory::Actuate,
        Some("industrial_control") => CapabilityCategory::IndustrialControl,
        Some("physical_control") => CapabilityCategory::PhysicalControl,
        // observe / 未知 / 缺省 → 最安全的只读类别。
        _ => CapabilityCategory::Observe,
    }
}

/// MarketCapability → 本机 CapabilityDescriptor。
/// 安全声明按 category 取默认（Observe/Compute 等只读/计算类零审批；
/// Actuate/控制类带完整安全门，doctor 会校验声明完整性）。
pub fn market_capability_to_descriptor(cap: &MarketCapability) -> CapabilityDescriptor {
    let category = map_category(cap.category.as_deref());
    let safety = CapabilitySafetyDeclaration::for_category(category);
    // 适配器元数据 + input schema 透传进 transport，供后续调用编排消费。
    let transport = Some(json!({
        "source": "share_market",
        "adapter": cap.adapter.clone().unwrap_or(Value::Null),
        "input_schema": cap.input_schema.clone().unwrap_or(Value::Null),
    }));
    CapabilityDescriptor {
        capability_id: cap.capability_id.clone(),
        name: if cap.name.trim().is_empty() {
            cap.capability_id.clone()
        } else {
            cap.name.clone()
        },
        capability_type: CapabilityType::Tool,
        version: "1.0.0".to_string(),
        description: cap.description.clone(),
        source_path: None,
        enabled: true,
        loaded_at: Some(Utc::now()),
        category,
        runtime_profile: Default::default(),
        safety,
        resource_budget: Some(json!({ "source": "share_market" })),
        transport,
        binding: Some(CapabilityBinding {
            capability_id: cap.capability_id.clone(),
            // share 市场能力经 MCP 适配层调用，不绑死后端（share 本质=能力接口层）。
            handler_kind: "share.market.mcp".to_string(),
            command_type: None,
            tool_id: Some(cap.capability_id.clone()),
            // 控制类需安全门：本机暂不能为远端市场能力提供物理联锁，标记 false，
            // doctor 会就 Actuate/控制类的不完整声明给出 finding（诚实暴露，不假绿）。
            safety_aware: matches!(
                category,
                CapabilityCategory::Observe
                    | CapabilityCategory::Configure
                    | CapabilityCategory::Compute
                    | CapabilityCategory::Communicate
            ),
            registered_at: Utc::now(),
        }),
        evidence_requirements: vec!["runtime_receipt".to_string()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// 单测用 mock 传输：按 method 返回预置 JSON-RPC envelope。
    struct MockTransport {
        responses: std::collections::HashMap<String, Value>,
        calls: RefCell<Vec<(String, Value)>>,
    }

    impl MockTransport {
        fn new() -> Self {
            Self {
                responses: std::collections::HashMap::new(),
                calls: RefCell::new(Vec::new()),
            }
        }
        fn with(mut self, method: &str, result: Value) -> Self {
            // 直接存 result（call 已剥 envelope），测试 parse 逻辑。
            self.responses.insert(method.to_string(), result);
            self
        }
    }

    impl MarketTransport for MockTransport {
        fn call(&self, method: &str, params: Value) -> Result<Value, MarketError> {
            self.calls
                .borrow_mut()
                .push((method.to_string(), params.clone()));
            self.responses
                .get(method)
                .cloned()
                .ok_or_else(|| MarketError::Transport(format!("no mock for {method}")))
        }
    }

    #[test]
    fn list_capabilities_parses_tools_array() {
        let transport = MockTransport::new().with(
            "tools/list",
            json!({
                "tools": [
                    {
                        "name": "calendar.create_event",
                        "description": "Create a calendar event",
                        "inputSchema": { "type": "object" },
                        "adapter": { "backend": "office-suite" },
                        "category": "actuate"
                    },
                    {
                        "name": "bookstack.search",
                        "description": "Search knowledge base",
                        "category": "observe"
                    }
                ]
            }),
        );
        let client = MarketClient::with_transport(transport);
        let caps = client.list_capabilities().unwrap();
        assert_eq!(caps.len(), 2);
        assert_eq!(caps[0].capability_id, "calendar.create_event");
        assert!(caps[0].input_schema.is_some());
        assert!(caps[0].adapter.is_some());
        assert_eq!(caps[0].category.as_deref(), Some("actuate"));
        assert_eq!(caps[1].capability_id, "bookstack.search");
    }

    #[test]
    fn list_capabilities_accepts_snake_case_and_capabilities_key() {
        let transport = MockTransport::new().with(
            "tools/list",
            json!({
                "capabilities": [
                    { "capability_id": "x.y", "title": "X Y", "input_schema": { "a": 1 } }
                ]
            }),
        );
        let client = MarketClient::with_transport(transport);
        let caps = client.list_capabilities().unwrap();
        assert_eq!(caps.len(), 1);
        assert_eq!(caps[0].capability_id, "x.y");
        assert_eq!(caps[0].name, "X Y");
        assert!(caps[0].input_schema.is_some());
    }

    #[test]
    fn list_capabilities_missing_array_is_protocol_error() {
        let transport = MockTransport::new().with("tools/list", json!({ "nope": true }));
        let client = MarketClient::with_transport(transport);
        assert!(matches!(
            client.list_capabilities(),
            Err(MarketError::Protocol(_))
        ));
    }

    #[test]
    fn fetch_contract_parses_capability_field() {
        let transport = MockTransport::new().with(
            "tools/call",
            json!({
                "capability": {
                    "name": "mail.send",
                    "description": "Send an email",
                    "inputSchema": { "type": "object", "required": ["to"] },
                    "adapter": { "backend": "agentnet-mail" },
                    "category": "communicate"
                }
            }),
        );
        let client = MarketClient::with_transport(transport);
        let contract = client.fetch_contract("mail.send").unwrap();
        assert_eq!(contract.capability.capability_id, "mail.send");
        assert_eq!(contract.capability.category.as_deref(), Some("communicate"));
        assert!(contract.capability.input_schema.is_some());
        assert!(!contract.raw.is_null());
    }

    #[test]
    fn fetch_contract_falls_back_to_requested_id() {
        // describe 只回 schema、无 id：用请求 id 兜底。
        let transport = MockTransport::new().with(
            "tools/call",
            json!({ "contract": { "name": "", "description": "schema only" } }),
        );
        let client = MarketClient::with_transport(transport);
        let contract = client.fetch_contract("fallback.id").unwrap();
        assert_eq!(contract.capability.capability_id, "fallback.id");
    }

    #[test]
    fn jsonrpc_error_maps_to_server_error() {
        let value = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": { "code": -32601, "message": "method not found" }
        });
        let err = parse_jsonrpc_result(value).unwrap_err();
        match err {
            MarketError::ServerError { code, message } => {
                assert_eq!(code, -32601);
                assert_eq!(message, "method not found");
            }
            other => panic!("expected ServerError, got {other:?}"),
        }
    }

    #[test]
    fn jsonrpc_result_extracted() {
        let value = json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [] } });
        let result = parse_jsonrpc_result(value).unwrap();
        assert!(result.get("tools").is_some());
    }

    #[test]
    fn category_mapping_defaults_to_observe() {
        assert_eq!(map_category(Some("configure")), CapabilityCategory::Configure);
        assert_eq!(map_category(Some("ACTUATE")), CapabilityCategory::Actuate);
        assert_eq!(map_category(Some("garbage")), CapabilityCategory::Observe);
        assert_eq!(map_category(None), CapabilityCategory::Observe);
    }

    #[test]
    fn register_into_catalog_makes_agent_self_aware() {
        let dir = tempfile::tempdir().unwrap();
        let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
        let transport = MockTransport::new().with(
            "tools/list",
            json!({
                "tools": [
                    {
                        "name": "bookstack.search",
                        "description": "Search KB",
                        "inputSchema": { "type": "object" },
                        "adapter": { "backend": "bookstack" },
                        "category": "observe"
                    }
                ]
            }),
        );
        let client = MarketClient::with_transport(transport);
        let registered = client.discover_and_register_all(&mut bootstrap).unwrap();
        assert_eq!(registered.len(), 1);

        let cap = bootstrap
            .list_capabilities()
            .iter()
            .find(|c| c.capability_id == "bookstack.search")
            .expect("market capability should be in local catalog");
        assert_eq!(cap.capability_type, CapabilityType::Tool);
        assert_eq!(cap.category, CapabilityCategory::Observe);
        // 适配器元数据透传进 transport，供后续调用编排消费。
        let transport_meta = cap.transport.as_ref().unwrap();
        assert_eq!(transport_meta["source"], "share_market");
        assert_eq!(transport_meta["adapter"]["backend"], "bookstack");
        // 经 MCP 适配层调用，不绑死后端。
        let binding = cap.binding.as_ref().unwrap();
        assert_eq!(binding.handler_kind, "share.market.mcp");
        assert_eq!(binding.tool_id.as_deref(), Some("bookstack.search"));
        assert!(binding.safety_aware); // observe 类零安全门

        // 注册后落盘，重载仍在 → agent 开机自知。
        let mut reloaded = CapabilityBootstrap::new(dir.path().to_path_buf());
        reloaded.load_all().unwrap();
        assert!(reloaded
            .list_capabilities()
            .iter()
            .any(|c| c.capability_id == "bookstack.search"));
    }

    #[test]
    fn control_capability_registered_but_flagged_by_doctor() {
        // actuate 类市场能力本机无法提供物理联锁 → safety_aware=false，doctor 诚实暴露。
        let dir = tempfile::tempdir().unwrap();
        let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
        let cap = MarketCapability {
            capability_id: "robot.arm.move".to_string(),
            name: "Robot Arm Move".to_string(),
            description: "Move physical arm".to_string(),
            input_schema: None,
            adapter: None,
            category: Some("physical_control".to_string()),
        };
        let descriptor = market_capability_to_descriptor(&cap);
        assert_eq!(descriptor.category, CapabilityCategory::PhysicalControl);
        assert!(!descriptor.binding.as_ref().unwrap().safety_aware);
        bootstrap.register_capability(descriptor).unwrap();

        let report = bootstrap.doctor("agin-test");
        assert_eq!(report.status, crate::capability::CapabilityDoctorStatus::Failed);
        assert!(report
            .findings
            .iter()
            .any(|f| f.contains("robot.arm.move")));
    }

    #[test]
    fn from_env_not_configured_when_unset() {
        // 端点未配置 → NotConfigured（不硬编码地址）。
        std::env::remove_var(MARKET_ENDPOINT_ENV);
        assert!(matches!(
            HttpMarketTransport::from_env(),
            Err(MarketError::NotConfigured(_))
        ));
    }

    #[test]
    fn placeholder_source_lists_demo_apps() {
        let client = MarketClient::with_transport(PlaceholderMarketSource);
        let caps = client.list_capabilities().unwrap();
        assert_eq!(caps.len(), 3);
        assert!(caps.iter().any(|c| c.capability_id == "agentnet.mail.send"));
        assert!(caps
            .iter()
            .any(|c| c.capability_id == "agentnet.forge.task.create"));
        assert!(caps
            .iter()
            .any(|c| c.capability_id == "agentnet.bookstack.search"));

        let mail = caps
            .iter()
            .find(|c| c.capability_id == "agentnet.mail.send")
            .unwrap();
        assert_eq!(mail.category.as_deref(), Some("communicate"));
        assert!(mail.input_schema.is_some());
        assert!(mail.adapter.is_some());
    }

    #[test]
    fn placeholder_source_fetches_contract() {
        let client = MarketClient::with_transport(PlaceholderMarketSource);
        let contract = client.fetch_contract("agentnet.mail.send").unwrap();
        assert_eq!(contract.capability.capability_id, "agentnet.mail.send");
        assert!(!contract.raw.is_null());
    }

    #[test]
    fn placeholder_source_registers_into_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
        let client = MarketClient::with_transport(PlaceholderMarketSource);
        let caps = client.list_capabilities().unwrap();
        let mail = caps
            .iter()
            .find(|c| c.capability_id == "agentnet.mail.send")
            .unwrap();
        let descriptor = client.register_into_catalog(&mut bootstrap, mail).unwrap();
        assert_eq!(descriptor.capability_id, "agentnet.mail.send");
        assert!(bootstrap
            .list_capabilities()
            .iter()
            .any(|c| c.capability_id == "agentnet.mail.send"));
    }
}
