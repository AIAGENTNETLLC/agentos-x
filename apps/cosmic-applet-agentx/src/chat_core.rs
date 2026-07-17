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

/// 人会话摘要（主/访客 + Office 可见锁态）。
#[derive(Debug, Clone)]
pub struct HumanSessionInfo {
    pub role: String,
    pub email: String,
    pub im_visible: bool,
    pub office_visible: bool,
    pub office_usable: bool,
    pub office_lock_reason: String,
}

/// GET /api/v1/ax/auth/session
pub async fn fetch_human_session() -> Option<HumanSessionInfo> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .ok()?;
    let resp = client
        .get(format!("{API_BASE}/api/v1/ax/auth/session"))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let v: serde_json::Value = resp.json().await.ok()?;
    let vis = v.get("visibility").cloned().unwrap_or(serde_json::json!({}));
    Some(HumanSessionInfo {
        role: v
            .get("role")
            .and_then(|x| x.as_str())
            .unwrap_or("guest")
            .to_string(),
        email: v
            .get("email")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        im_visible: vis
            .get("im_visible")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        office_visible: vis
            .get("office_visible")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        office_usable: vis
            .get("office_usable")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        office_lock_reason: vis
            .get("office_lock_reason")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
    })
}

/// POST 主账号登录（IM account-login via agentx-api）。
pub async fn main_login(email: String, password: String) -> Result<HumanSessionInfo, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(45))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/auth/main-login"))
        .json(&serde_json::json!({ "email": email, "password": password }))
        .send()
        .await
        .map_err(|e| format!("login network: {e}"))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("login HTTP {status}: {}", body.chars().take(200).collect::<String>()));
    }
    // 重新 GET session 统一解析
    fetch_human_session()
        .await
        .ok_or_else(|| "login ok but session fetch failed".into())
}

/// POST 切访客。
pub async fn switch_guest() -> Result<HumanSessionInfo, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/auth/guest"))
        .send()
        .await
        .map_err(|e| format!("guest: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("guest HTTP {}", resp.status()));
    }
    fetch_human_session()
        .await
        .ok_or_else(|| "guest ok but session fetch failed".into())
}

/// POST 设备/会话 access 续期（SESSION_DEVICE silent renew）。
pub async fn session_renew() -> Result<HumanSessionInfo, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/auth/session-renew"))
        .send()
        .await
        .map_err(|e| format!("session-renew: {e}"))?;
    if !resp.status().is_success() {
        let t = resp.text().await.unwrap_or_default();
        return Err(format!(
            "session-renew failed: {}",
            t.chars().take(200).collect::<String>()
        ));
    }
    fetch_human_session()
        .await
        .ok_or_else(|| "session-renew ok but session fetch failed".into())
}

/// POST Office 权益刷新（license / entitlement URL）。
pub async fn office_refresh() -> Result<HumanSessionInfo, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/auth/office-refresh"))
        .send()
        .await
        .map_err(|e| format!("office-refresh: {e}"))?;
    if !resp.status().is_success() {
        let t = resp.text().await.unwrap_or_default();
        return Err(format!("office-refresh failed: {}", t.chars().take(200).collect::<String>()));
    }
    fetch_human_session()
        .await
        .ok_or_else(|| "office-refresh ok but session fetch failed".into())
}

/// 成熟 OS 设置摘要（桌面设置页用）。
#[derive(Debug, Clone, Default)]
pub struct OsSettingsInfo {
    pub hostname: String,
    pub timezone: String,
    pub time_local: String,
    pub kernel: String,
    pub ssh_line: String,
    pub network_line: String,
    pub office_line: String,
    pub policy_line: String,
    pub role: String,
}

/// GET /api/v1/ax/settings/summary
pub async fn fetch_os_settings() -> Option<OsSettingsInfo> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .ok()?;
    let resp = client
        .get(format!("{API_BASE}/api/v1/ax/settings/summary"))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let j: serde_json::Value = resp.json().await.ok()?;
    let ssh = j.get("ssh").cloned().unwrap_or_default();
    let net = j.get("network").cloned().unwrap_or_default();
    let office = j.get("office").cloned().unwrap_or_default();
    let policy = j.get("policy").cloned().unwrap_or_default();
    let session = j.get("session").cloned().unwrap_or_default();
    Some(OsSettingsInfo {
        hostname: j.get("hostname").and_then(|x| x.as_str()).unwrap_or("—").into(),
        timezone: j.get("timezone").and_then(|x| x.as_str()).unwrap_or("—").into(),
        time_local: j.get("time_local").and_then(|x| x.as_str()).unwrap_or("—").into(),
        kernel: j.get("kernel").and_then(|x| x.as_str()).unwrap_or("—").into(),
        ssh_line: format!(
            "{}: {}",
            ssh.get("unit").and_then(|x| x.as_str()).unwrap_or("ssh"),
            if ssh.get("active").and_then(|x| x.as_bool()).unwrap_or(false) {
                "active"
            } else {
                "inactive"
            }
        ),
        network_line: format!(
            "{} · DNS {}",
            net.get("overall").and_then(|x| x.as_str()).unwrap_or("—"),
            if net.get("dns_ok").and_then(|x| x.as_bool()).unwrap_or(false) {
                "ok"
            } else {
                "fail"
            }
        ),
        office_line: {
            let vis = office.get("visible").and_then(|x| x.as_bool()).unwrap_or(false);
            let usable = office.get("usable").and_then(|x| x.as_bool()).unwrap_or(false);
            if !vis {
                "不可见（访客）".into()
            } else if usable {
                "已开权".into()
            } else {
                format!(
                    "可见·锁 {}",
                    office
                        .get("lock_reason")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                )
            }
        },
        policy_line: format!(
            "系统写={} Office写={}",
            policy
                .get("system_write_allowed")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
            policy
                .get("office_write_allowed")
                .and_then(|x| x.as_bool())
                .unwrap_or(false)
        ),
        role: session
            .get("role")
            .and_then(|x| x.as_str())
            .unwrap_or("guest")
            .into(),
    })
}

pub async fn settings_set_hostname(name: String) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/settings/hostname"))
        .json(&serde_json::json!({ "name": name }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(resp.text().await.unwrap_or_else(|_| "hostname failed".into()))
    }
}

pub async fn settings_set_timezone(tz: String) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/settings/timezone"))
        .json(&serde_json::json!({ "tz": tz }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(resp.text().await.unwrap_or_else(|_| "timezone failed".into()))
    }
}

pub async fn settings_ssh_enable() -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/settings/ssh/enable"))
        .send()
        .await
        .map_err(|e| format!("启用 SSH 失败：{e}"))?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(api_err_body(resp).await)
    }
}

pub async fn settings_apply_dhcp() -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/settings/network/apply"))
        .json(&serde_json::json!({ "mode": "dhcp" }))
        .send()
        .await
        .map_err(|e| format!("应用 DHCP 失败：{e}"))?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(api_err_body(resp).await)
    }
}

pub async fn settings_firewall_apply() -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/settings/firewall/apply"))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(resp.text().await.unwrap_or_else(|_| "firewall failed".into()))
    }
}

/// 按语言代码联动 locale/keymap（zh-CN / en）。
pub async fn settings_set_locale_lang(language: String) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/settings/locale"))
        .json(&serde_json::json!({ "language": language }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(api_err_body(resp).await)
    }
}

/// 从 API 错误响应提取人类可读 message/error。
async fn api_err_body(resp: reqwest::Response) -> String {
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
        if let Some(m) = v.get("message").and_then(|x| x.as_str()) {
            return m.to_string();
        }
        if let Some(m) = v.get("error").and_then(|x| x.as_str()) {
            return m.to_string();
        }
    }
    if text.is_empty() {
        format!("HTTP {status}")
    } else {
        text.chars().take(400).collect()
    }
}

// ─── 网络详情 / 应用 ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct NetworkIfaceInfo {
    pub name: String,
    pub iface_type: String,
    pub state: String,
    pub addresses: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct NetworkDetailInfo {
    pub overall: String,
    pub dns_ok: bool,
    pub internet_ok: bool,
    pub primary_ip: Option<String>,
    pub gateway: Option<String>,
    pub dns: Vec<String>,
    pub interfaces: Vec<NetworkIfaceInfo>,
    pub recommendations: Vec<String>,
}

/// GET /api/v1/ax/settings/network
pub async fn fetch_network_detail() -> Result<NetworkDetailInfo, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(format!("{API_BASE}/api/v1/ax/settings/network"))
        .send()
        .await
        .map_err(|e| format!("读取网络失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(api_err_body(resp).await);
    }
    let j: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("网络响应解析失败：{e}"))?;
    let mut interfaces = Vec::new();
    if let Some(arr) = j.get("interfaces").and_then(|x| x.as_array()) {
        for it in arr {
            let addresses = it
                .get("addresses")
                .and_then(|x| x.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            interfaces.push(NetworkIfaceInfo {
                name: it
                    .get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("?")
                    .into(),
                iface_type: it
                    .get("iface_type")
                    .and_then(|x| x.as_str())
                    .unwrap_or("other")
                    .into(),
                state: it
                    .get("state")
                    .and_then(|x| x.as_str())
                    .unwrap_or("?")
                    .into(),
                addresses,
            });
        }
    }
    let dns = j
        .get("dns")
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let recs = j
        .get("recommendations")
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    Ok(NetworkDetailInfo {
        overall: j
            .get("overall")
            .and_then(|x| x.as_str())
            .unwrap_or("—")
            .into(),
        dns_ok: j.get("dns_ok").and_then(|x| x.as_bool()).unwrap_or(false),
        internet_ok: j
            .get("internet_ok")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        primary_ip: j
            .get("primary_ip")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
        gateway: j
            .get("gateway")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
        dns,
        interfaces,
        recommendations: recs,
    })
}

/// POST network/apply DHCP
pub async fn settings_apply_network_dhcp() -> Result<String, String> {
    settings_apply_dhcp()
        .await
        .map(|_| "DHCP 已应用".into())
}

/// POST network/apply Static
pub async fn settings_apply_network_static(
    ip: String,
    prefix_len: u8,
    gateway: String,
    dns: Vec<String>,
) -> Result<String, String> {
    if ip.trim().is_empty() || gateway.trim().is_empty() {
        return Err("静态配置：IP 与网关必填".into());
    }
    if prefix_len == 0 || prefix_len > 32 {
        return Err("静态配置：掩码前缀须在 1–32".into());
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(45))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/settings/network/apply"))
        .json(&serde_json::json!({
            "mode": "static",
            "ip": ip.trim(),
            "prefix_len": prefix_len,
            "gateway": gateway.trim(),
            "dns": dns,
        }))
        .send()
        .await
        .map_err(|e| format!("应用静态网络失败：{e}"))?;
    if resp.status().is_success() {
        Ok(format!("静态网络已应用：{ip}/{prefix_len}"))
    } else {
        Err(api_err_body(resp).await)
    }
}

// ─── SSH 产品页 ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct SshProductInfo {
    pub unit: String,
    pub active: bool,
    pub enabled: Option<bool>,
    pub listen_hint: String,
    pub port: u16,
    pub primary_ip: Option<String>,
    pub addresses: Vec<String>,
    pub username: String,
    pub password_hint: String,
    pub root_username: String,
    pub root_password_hint: String,
    pub connect_command: String,
    pub notes: Vec<String>,
}

/// GET /api/v1/ax/settings/ssh
pub async fn fetch_ssh_product() -> Result<SshProductInfo, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(format!("{API_BASE}/api/v1/ax/settings/ssh"))
        .send()
        .await
        .map_err(|e| format!("读取 SSH 状态失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(api_err_body(resp).await);
    }
    let j: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("SSH 响应解析失败：{e}"))?;
    let notes = j
        .get("notes")
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let addresses = j
        .get("addresses")
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    Ok(SshProductInfo {
        unit: j
            .get("unit")
            .and_then(|x| x.as_str())
            .unwrap_or("ssh")
            .into(),
        active: j.get("active").and_then(|x| x.as_bool()).unwrap_or(false),
        enabled: j.get("enabled").and_then(|x| x.as_bool()),
        listen_hint: j
            .get("listen_hint")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .into(),
        port: j.get("port").and_then(|x| x.as_u64()).unwrap_or(22) as u16,
        primary_ip: j
            .get("primary_ip")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
        addresses,
        username: j
            .get("username")
            .and_then(|x| x.as_str())
            .unwrap_or("agentx")
            .into(),
        password_hint: j
            .get("password_hint")
            .and_then(|x| x.as_str())
            .unwrap_or("agentx")
            .into(),
        root_username: j
            .get("root_username")
            .and_then(|x| x.as_str())
            .unwrap_or("root")
            .into(),
        root_password_hint: j
            .get("root_password_hint")
            .and_then(|x| x.as_str())
            .unwrap_or("agentx")
            .into(),
        connect_command: j
            .get("connect_command")
            .and_then(|x| x.as_str())
            .unwrap_or("ssh agentx@<IP>")
            .into(),
        notes,
    })
}

pub async fn settings_ssh_restart() -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/settings/ssh/restart"))
        .send()
        .await
        .map_err(|e| format!("重启 SSH 失败：{e}"))?;
    if resp.status().is_success() {
        Ok("SSH 已重启".into())
    } else {
        Err(api_err_body(resp).await)
    }
}

pub async fn settings_ssh_enable_msg() -> Result<String, String> {
    settings_ssh_enable()
        .await
        .map(|_| "SSH 已启用（密码登录 agentx/agentx）".into())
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

// ─── T-PROJ-2：投影层（检查点推送 + 人类反馈） ───────────────────────────────

/// 推送事件类型：侧栏从 SSE `/push` 收到的文本可能是 JSON 信封或纯文本。
/// JSON 信封按 `type` 字段分发；纯文本走原有对话气泡路径。
#[derive(Debug, Clone)]
pub enum PushEvent {
    /// 纯文本消息（原有 /notify 通道）。
    Text(String),
    /// 检查点推送（agent 请求人类审阅）。
    Checkpoint {
        checkpoint_id: String,
        task_id: String,
        summary: String,
        payload_type: String,
        requires_review: bool,
    },
    /// 反馈回执（已审阅·用于多端同步）。
    Feedback {
        checkpoint_id: String,
        task_id: String,
        decision: String,
    },
}

/// 解析 SSE 推送文本为 PushEvent。
/// 非合法 JSON 或缺少 type 字段 → 当作纯文本处理（向后兼容）。
pub fn parse_push_event(text: &str) -> PushEvent {
    let trimmed = text.trim();
    if !trimmed.starts_with('{') {
        return PushEvent::Text(text.to_string());
    }
    let v: serde_json::Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(_) => return PushEvent::Text(text.to_string()),
    };
    let kind = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
    match kind {
        "checkpoint" => {
            let checkpoint_id = v.get("checkpoint_id").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let task_id = v.get("task_id").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let summary = v.get("summary").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let payload_type = v.get("payload_type").and_then(|x| x.as_str()).unwrap_or("text").to_string();
            let requires_review = v.get("requires_review").and_then(|x| x.as_bool()).unwrap_or(true);
            PushEvent::Checkpoint { checkpoint_id, task_id, summary, payload_type, requires_review }
        }
        "projection_feedback" => {
            let checkpoint_id = v.get("checkpoint_id").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let task_id = v.get("task_id").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let decision = v.get("decision").and_then(|x| x.as_str()).unwrap_or("").to_string();
            PushEvent::Feedback { checkpoint_id, task_id, decision }
        }
        _ => PushEvent::Text(text.to_string()),
    }
}

/// 拉取待审阅检查点列表 → 简化结构（侧栏渲染卡片用）。失败返空 Vec。
pub async fn fetch_pending_projections() -> Vec<PendingCheckpoint> {
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };
    let resp = match client
        .get(format!("{API_BASE}/api/v1/ax/projection/pending"))
        .send()
        .await
    {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };
    let json: serde_json::Value = match resp.json().await {
        Ok(j) => j,
        Err(_) => return Vec::new(),
    };
    let arr = json.get("pending").and_then(|p| p.as_array());
    match arr {
        Some(arr) => arr.iter().map(parse_pending_checkpoint).collect(),
        None => Vec::new(),
    }
}

/// 待审阅检查点（侧栏卡片渲染用·字段宽松解析）。
#[derive(Debug, Clone)]
pub struct PendingCheckpoint {
    pub id: String,
    pub task_id: String,
    pub summary: String,
    pub created_at: u64,
    pub requires_review: bool,
}

fn parse_pending_checkpoint(v: &serde_json::Value) -> PendingCheckpoint {
    PendingCheckpoint {
        id: v.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        task_id: v.get("task_id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        summary: v.get("summary").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        created_at: v.get("created_at").and_then(|x| x.as_u64()).unwrap_or(0),
        requires_review: v.get("requires_review").and_then(|x| x.as_bool()).unwrap_or(true),
    }
}

/// 提交人类反馈 → 成功返回 true。失败返 false（侧栏显示重试提示）。
pub async fn submit_projection_feedback(
    checkpoint_id: String,
    decision: &str,
    comment: Option<String>,
) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let body = serde_json::json!({
        "decision": decision,
        "comment": comment,
    });
    let resp = client
        .post(format!(
            "{API_BASE}/api/v1/ax/projection/{checkpoint_id}/feedback"
        ))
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
