// ─── AgentX 对话核心（applet popup 与常驻侧栏共享）────────────────────────────
//
// 把对话相关的「数据类型 + daemon IPC + SSE 订阅」抽成共享模块，applet（点击弹
// popup）与 sidebar（layer-shell 右侧常驻栏）复用同一套，避免复制粘贴两份对话逻辑
// 和两份 HTTP 客户端。两端 IPC 完全一致：
//   · POST  /api/v1/ax/chat        发消息 → agent 回复
//   · GET   /api/v1/ax/llm-config  读/POST 写 LLM 配置
//   · GET   /api/v1/ax/capacity    产能 / 订阅
//   · GET   /api/v1/ax/push        SSE，daemon 主动推送

use futures::{SinkExt, StreamExt};

pub const API_BASE: &str = "http://127.0.0.1:18086";

/// 协议下拉项（idx → API 协议串）。技术 ID 不翻译。
pub const PROTOCOL_LABELS: [&str; 3] = ["OpenAI Chat", "OpenAI Responses", "Anthropic"];
pub const PROTOCOL_IDS: [&str; 3] = ["openai_chat", "openai_responses", "anthropic"];

// ─── 消息条目 ─────────────────────────────────────────────────────────────────

/// 气泡内容：Greeting 随语言翻译；Text 是真实对话原文不翻译。
#[derive(Debug, Clone)]
pub enum ChatBody {
    Greeting,
    Text(String),
}

#[derive(Debug, Clone)]
pub struct ChatMessage {
    pub is_user: bool,
    pub body: ChatBody,
}

impl ChatMessage {
    pub fn greeting() -> Self {
        Self { is_user: false, body: ChatBody::Greeting }
    }
    pub fn user(text: String) -> Self {
        Self { is_user: true, body: ChatBody::Text(text) }
    }
    pub fn agent(text: String) -> Self {
        Self { is_user: false, body: ChatBody::Text(text) }
    }
    /// 渲染文字（Greeting 经 i18n，Text 原文）。
    pub fn render_text(&self) -> String {
        match &self.body {
            ChatBody::Greeting => crate::fl!("greeting"),
            ChatBody::Text(s) => s.clone(),
        }
    }
    pub fn is_text(&self) -> bool {
        matches!(self.body, ChatBody::Text(_))
    }
}

/// 从消息列表构造发往 daemon 的历史（最近 20 条文本气泡，Greeting 不进历史）。
/// `skip_last` = 跳过末尾几条（通常 1，跳过刚 push 的用户消息）。
pub fn build_history(messages: &[ChatMessage], skip_last: usize) -> Vec<(bool, String)> {
    messages
        .iter()
        .rev()
        .skip(skip_last)
        .filter(|m| m.is_text())
        .take(20)
        .map(|m| (m.is_user, m.render_text()))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

// ─── 产能数据结构 ────────────────────────────────────────────────────────────

// 手动 serde_json::Value 解析（applet 无 serde derive 依赖·缺字段给默认）。
#[derive(Debug, Clone)]
pub struct CapacityInfo {
    pub subscription_active: bool,
    pub balance: f64,
    pub period_debited_micros: i64,
    pub reason: String,
}

// ─── HTTP：对话 ───────────────────────────────────────────────────────────────

pub async fn send_chat(message: String, history: Vec<(bool, String)>) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;

    let body = serde_json::json!({ "message": message, "history": history });

    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/chat"))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("agentx-api 未响应（{e}）"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("HTTP {status}: {body}"));
    }

    let json: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
    json["reply"]
        .as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| "响应格式异常：缺少 reply 字段".to_string())
}

// ─── HTTP：LLM 配置 ───────────────────────────────────────────────────────────

/// 拉当前 LLM 配置 → (protocol_idx, base_url, model, has_key)。失败返 None。
pub async fn fetch_llm_config() -> Option<(usize, String, String, bool)> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .ok()?;
    let resp = client
        .get(format!("{API_BASE}/api/v1/ax/llm-config"))
        .send()
        .await
        .ok()?;
    let json: serde_json::Value = resp.json().await.ok()?;
    let protocol = json["protocol"].as_str().unwrap_or("openai_chat");
    let idx = PROTOCOL_IDS.iter().position(|p| *p == protocol).unwrap_or(0);
    let base_url = json["base_url"].as_str().unwrap_or("").to_string();
    let model = json["model"].as_str().unwrap_or("").to_string();
    let has_key = json["has_api_key"].as_bool().unwrap_or(false);
    Some((idx, base_url, model, has_key))
}

/// 拉产能数据 → CapacityInfo。失败返 None（镜像 fetch_llm_config 范式）。
pub async fn fetch_capacity() -> Option<CapacityInfo> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .ok()?;
    let resp = client
        .get(format!("{API_BASE}/api/v1/ax/capacity"))
        .send()
        .await
        .ok()?;
    let json: serde_json::Value = resp.json().await.ok()?;
    Some(CapacityInfo {
        subscription_active: json["subscription_active"].as_bool().unwrap_or(false),
        balance: json["balance"].as_f64().unwrap_or(0.0),
        period_debited_micros: json["period_debited_micros"].as_i64().unwrap_or(0),
        reason: json["reason"].as_str().unwrap_or("").to_string(),
    })
}

pub async fn save_llm_config(
    protocol: String,
    base_url: String,
    model: String,
    api_key: String,
) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let body = serde_json::json!({
        "protocol": protocol,
        "base_url": base_url,
        "model": model,
        "api_key": api_key,
    });
    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/llm-config"))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("agentx-api 未响应（{e}）"))?;
    if resp.status().is_success() {
        Ok(())
    } else {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        Err(format!("HTTP {status}: {body}"))
    }
}

// ─── SSE：daemon 主动推送订阅 ─────────────────────────────────────────────────

/// 长生命周期订阅 helper：连 /api/v1/ax/push（SSE），每条 `data:` 行 → 经 `wrap`
/// 包装成调用方的 Message 发出。连接断开后退避 3s 自动重连。两端 subscription 复用。
pub fn push_stream<M, F>(wrap: F) -> impl futures::Stream<Item = M>
where
    M: Send + 'static,
    F: Fn(String) -> M + Send + Clone + 'static,
{
    cosmic::iced::stream::channel(64, move |mut output| {
        let wrap = wrap.clone();
        async move {
            loop {
                let _ = stream_push_events(&mut output, &wrap).await;
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            }
        }
    })
}

async fn stream_push_events<M, F>(
    output: &mut futures::channel::mpsc::Sender<M>,
    wrap: &F,
) -> Result<(), String>
where
    F: Fn(String) -> M,
{
    let client = reqwest::Client::new();
    let resp = client
        .get(format!("{API_BASE}/api/v1/ax/push"))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let mut stream = resp.bytes_stream();
    let mut buf = String::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        buf.push_str(&String::from_utf8_lossy(&chunk));
        // SSE：事件以空行（\n\n）分隔，data: 行携带负载。
        while let Some(pos) = buf.find("\n\n") {
            let block: String = buf.drain(..pos + 2).collect();
            for line in block.lines() {
                if let Some(data) = line.strip_prefix("data:") {
                    let text = data.trim().to_string();
                    if !text.is_empty() {
                        let _ = output.send(wrap(text)).await;
                    }
                }
            }
        }
    }
    Ok(())
}
