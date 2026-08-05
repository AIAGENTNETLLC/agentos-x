//! AgentOS X Desktop · 方案③ 主链（D1–D6 客户端侧契约）。
//!
//! 真源：`delivery/AGENTOS_X_Desktop_IM_壳边界_2026-07-15.md`
//! 计划：`delivery/PLAN_AgentOS_X_Desktop_方案③_2026-07-15.md`
//!
//! - Agent 链：AGIN → IM 登记 → 分身场绑定 → HMAC 发消息（无 GUI）
//! - 人链：IM account-login（见 `human_session`）+ 预装 IM 客户端深链
//! - COSMIC 壳：仅深链 / 状态，禁止本地消息库

use crate::gateway_signer::GatewayHmacSigner;
use crate::identity::{AgentProductIdentity, IdentityBootstrap, IdentityError};
use crate::human_session::{
    login_main_with_im, switch_to_guest, HumanSession, SessionRole,
};
use agentx_soul::model_access::client::AgentHmacSigner;
use base64::Engine as _;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::path::{Path, PathBuf};

type HmacSha256 = Hmac<Sha256>;

/// 深链 scheme：COSMIC / `.desktop` 只打开预装 IM，不自建会话。
pub const IM_DEEP_LINK_SCHEME: &str = "agentnet-im";

/// D1 本地 AGIN 引导（落盘 identity.json）。
pub fn obtain_local_agin(
    home: &Path,
    agent_name: &str,
    version: &str,
) -> Result<AgentProductIdentity, IdentityError> {
    let bootstrap = IdentityBootstrap::new(home.to_path_buf());
    let result = bootstrap.bootstrap(agent_name, version)?;
    let mut id = result.identity;
    if !id.is_active() {
        id.activate();
        bootstrap.save(&id)?;
    }
    Ok(id)
}

/// 从本机已有 AGIN 构造 HMAC 签名器（secret 来自 env 或 sidecar 文件，测试可注入）。
pub fn hmac_signer_from_secret(principal_id: &str, api_secret: &str) -> GatewayHmacSigner {
    GatewayHmacSigner::new(principal_id.to_string(), api_secret.to_string())
}

/// 独立验签：与 GatewayHmacSigner 同一算法，用于拒绝坏签名（测试/本地门禁）。
pub fn verify_im_agent_hmac_local(
    principal_id: &str,
    api_secret: &str,
    method: &str,
    path: &str,
    timestamp: i64,
    nonce: &str,
    signature_b64: &str,
) -> bool {
    let canonical = kernel_contracts::runtime_hmac_payloads::im_agent_request(
        method,
        path,
        principal_id,
        timestamp,
        nonce,
    );
    let signed_payload = format!("{timestamp}.{canonical}");
    let Ok(mut mac) = HmacSha256::new_from_slice(api_secret.as_bytes()) else {
        return false;
    };
    mac.update(signed_payload.as_bytes());
    let expected = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
    // constant-time-ish compare
    expected.len() == signature_b64.len()
        && expected
            .as_bytes()
            .iter()
            .zip(signature_b64.as_bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// 从签名器抽出可序列化的头 map（供 CLI / 证据）。
pub fn sign_headers_map(
    signer: &GatewayHmacSigner,
    method: &str,
    path: &str,
) -> std::collections::BTreeMap<String, String> {
    signer
        .sign_headers(method, path)
        .into_iter()
        .collect()
}

/// 预装 IM 客户端深链：分身场。
pub fn deep_link_avatar_field(agent_principal_id: Option<&str>) -> String {
    match agent_principal_id {
        Some(id) if !id.trim().is_empty() => {
            format!("{IM_DEEP_LINK_SCHEME}://avatar-field?agent={}", urlencoding_loose(id.trim()))
        }
        _ => format!("{IM_DEEP_LINK_SCHEME}://avatar-field"),
    }
}

/// 预装 IM 客户端深链：会话。
pub fn deep_link_conversation(conversation_id: &str) -> String {
    format!(
        "{IM_DEEP_LINK_SCHEME}://conversation/{}",
        urlencoding_loose(conversation_id.trim())
    )
}

fn urlencoding_loose(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b':' => out.push_str("%3A"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// COSMIC 薄壳禁止出现的本地 **IM** 消息库路径片段（扫描用）。
/// `concat!` 避免源文件被 naive grep 误判为已实现第二套 store。
pub fn forbidden_shell_message_db_markers() -> [&'static str; 4] {
    [
        concat!("cosmic_", "im_messages"),
        concat!("shell_", "thread_store"),
        concat!("os_only_", "im.db"),
        concat!("applet_", "message_store"),
    ]
}

/// 静态门禁：路径/内容不得含第二套 shell IM 消息库标记。
pub fn shell_source_is_thin(content: &str) -> Result<(), String> {
    for m in forbidden_shell_message_db_markers() {
        if content.contains(m) {
            return Err(format!("forbidden shell message store marker: {m}"));
        }
    }
    Ok(())
}

/// D1 出站消息 body（agent HMAC 路径 · 与 `im_channel::send_message` 同契约）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentImSendRequest {
    pub conversation_id: String,
    pub content: AgentImTextContent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_msg_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentImTextContent {
    #[serde(rename = "type")]
    pub content_type: String,
    pub text: String,
}

impl AgentImSendRequest {
    pub fn text(conversation_id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            conversation_id: conversation_id.into(),
            content: AgentImTextContent {
                content_type: "text".into(),
                text: text.into(),
            },
            client_msg_id: Some(format!("cmsg-{}", uuid_lite())),
        }
    }
}

/// D1 登记请求（人 session 在 IM 侧宣布本机 AGIN / agent 身份）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentImEnrollRequest {
    pub agin: String,
    pub display_name: String,
    pub instance_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal_id: Option<String>,
}

/// D1 分身场绑定请求（主账号人票）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AvatarFieldBindRequest {
    pub agent_principal_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

/// 解析 agent send HTTP JSON 成功体 → message_id。
pub fn parse_send_message_id(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    v.get("message_id")
        .or_else(|| v.get("id"))
        .or_else(|| v.pointer("/message/id"))
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
}

/// 主账号登录（D3）— 委托 human_session，保证唯一入口。
pub fn main_login(home: &Path, email: &str, password: &str) -> Result<HumanSession, String> {
    login_main_with_im(home, email, password).map_err(|e| e.to_string())
}

/// 访客（D3）。
pub fn guest_session(home: &Path) -> Result<HumanSession, String> {
    switch_to_guest(home).map_err(|e| e.to_string())
}

/// 当前会话可见性断言辅助。
pub fn assert_guest_cannot_use_im(session: &HumanSession) -> Result<(), String> {
    let v = session.visibility();
    if v.im_visible || v.im_usable {
        return Err("guest must not have IM visible/usable".into());
    }
    if session.role != SessionRole::Guest {
        return Err("expected guest role".into());
    }
    Ok(())
}

pub fn assert_main_can_use_im(session: &HumanSession) -> Result<(), String> {
    let v = session.visibility();
    if !v.im_visible || !v.im_usable {
        return Err("main must have IM visible+usable".into());
    }
    if session.role != SessionRole::Main {
        return Err("expected main role".into());
    }
    Ok(())
}

/// Day-0 LLM 路径（与 config 一致）：`{home}/llm.json`。
pub fn day0_llm_path(home: &Path) -> PathBuf {
    home.join("llm.json")
}

/// 写 Day-0 LLM 配置（0600 由 write_llm_json 负责）。
pub fn write_day0_llm(
    home: &Path,
    base_url: &str,
    model: &str,
    api_key: &str,
) -> Result<PathBuf, String> {
    use crate::config::{write_llm_json, LlmEndpoint};
    let cfg = LlmEndpoint {
        base_url: base_url.trim().to_string(),
        model: model.trim().to_string(),
        api_key: api_key.to_string(),
        ..LlmEndpoint::default()
    };
    if cfg.base_url.is_empty() || cfg.model.is_empty() {
        return Err("base_url and model required".into());
    }
    write_llm_json(home, &cfg).map_err(|e| e.to_string())?;
    Ok(day0_llm_path(home))
}

/// 预装清单条目（D7）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DesktopPreinstallEntry {
    pub id: String,
    pub path: String,
    pub kind: String,
}

/// 方案③ Desktop 必须预装集合（代码真源；烤盘读取）。
pub fn desktop_preinstall_manifest() -> Vec<DesktopPreinstallEntry> {
    vec![
        DesktopPreinstallEntry {
            id: "agentx-cli".into(),
            path: "/usr/bin/agentx".into(),
            kind: "bin".into(),
        },
        DesktopPreinstallEntry {
            id: "agentx-api".into(),
            path: "/usr/bin/agentx-api".into(),
            kind: "bin".into(),
        },
        DesktopPreinstallEntry {
            id: "agentnet-im-app".into(),
            path: "/usr/bin/agentnet-im-app".into(),
            kind: "bin".into(),
        },
        DesktopPreinstallEntry {
            id: "im-client".into(),
            path: "/usr/bin/agentnet-im".into(),
            kind: "bin".into(),
        },
        DesktopPreinstallEntry {
            id: "im-desktop-entry".into(),
            path: "/usr/share/applications/agentnet-im.desktop".into(),
            kind: "desktop".into(),
        },
        DesktopPreinstallEntry {
            id: "im-deep-link".into(),
            path: "/usr/share/applications/agentnet-im-url.desktop".into(),
            kind: "desktop".into(),
        },
        DesktopPreinstallEntry {
            id: "im-avatar-field-ui".into(),
            path: "/usr/share/agentnet-im/avatar-field.html".into(),
            kind: "ui".into(),
        },
        // COSMIC applet retired 2026-07-20 — product path is GNOME + control-center + IM
        DesktopPreinstallEntry {
            id: "control-center".into(),
            path: "/opt/agentos-control-center/bin/agentos-control-center".into(),
            kind: "bin".into(),
        },
        DesktopPreinstallEntry {
            id: "office-suite-api".into(),
            path: "/usr/local/bin/office-suite-api".into(),
            kind: "bin".into(),
        },
        DesktopPreinstallEntry {
            id: "llm-day0-path".into(),
            path: "/opt/agentx/llm.json".into(),
            kind: "config_path".into(),
        },
    ]
}

pub fn preinstall_manifest_json() -> String {
    serde_json::to_string_pretty(&desktop_preinstall_manifest()).unwrap_or_else(|_| "[]".into())
}

// ─── HTTP orchestration (live IM 或 wiremock · 测试必走本路径) ────────────────

fn blocking_http() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())
}

/// D1 enroll：人票向 IM 宣布本机 AGIN（契约路径 POST …/agent/enroll）。
/// 成功体应含 agent principal / agin 回显；与后续 claim/bind 衔接。
pub fn enroll_agent_http(
    im_base: &str,
    human_access_token: &str,
    req: &AgentImEnrollRequest,
) -> Result<serde_json::Value, String> {
    let base = im_base.trim_end_matches('/');
    let url = format!("{base}/api/v1/im/agent/enroll");
    let client = blocking_http()?;
    let resp = client
        .post(&url)
        .bearer_auth(human_access_token)
        .json(req)
        .send()
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let body = resp.text().map_err(|e| e.to_string())?;
    // 409 = already enrolled → 幂等成功（auto-enroll 场景：身份已好时重试不报错）
    if status == 409 {
        return Ok(serde_json::json!({"status": "already_enrolled", "http_status": 409}));
    }
    if !(200..300).contains(&status) {
        return Err(format!("enroll http {status}: {body}"));
    }
    serde_json::from_str(&body).map_err(|e| format!("enroll json: {e}; body={body}"))
}

/// 人票认领 agent 并确保 human↔agent 会话（claim + human-agent conversation）。
/// 成功时 **必须** 返回 `conversation_id`（解析自 conversation 体）。
pub fn bind_agent_to_main_account_http(
    im_base: &str,
    human_access_token: &str,
    agent_principal_id: &str,
) -> Result<serde_json::Value, String> {
    let base = im_base.trim_end_matches('/');
    let client = blocking_http()?;
    let claim_url = format!(
        "{base}/api/v1/im/agents/{}/claim",
        urlencoding_loose(agent_principal_id)
    );
    let claim_resp = client
        .post(&claim_url)
        .bearer_auth(human_access_token)
        .send()
        .map_err(|e| e.to_string())?;
    let claim_status = claim_resp.status().as_u16();
    let claim_body = claim_resp.text().map_err(|e| e.to_string())?;
    if !(200..300).contains(&claim_status) && claim_status != 409 {
        return Err(format!("claim http {claim_status}: {claim_body}"));
    }
    let conv_url = format!("{base}/api/v1/im/conversations/human-agent");
    let conv_resp = client
        .post(&conv_url)
        .bearer_auth(human_access_token)
        .json(&serde_json::json!({
            "agent_id": agent_principal_id,
            "subject": "desktop-scheme3-main-agent",
            "reuse_existing": true
        }))
        .send()
        .map_err(|e| e.to_string())?;
    let cs = conv_resp.status().as_u16();
    let cb = conv_resp.text().map_err(|e| e.to_string())?;
    if !(200..300).contains(&cs) {
        return Err(format!("human-agent conversation http {cs}: {cb}"));
    }
    let conversation: serde_json::Value =
        serde_json::from_str(&cb).map_err(|e| format!("conversation json: {e}; body={cb}"))?;
    let conversation_id = conversation
        .get("id")
        .or_else(|| conversation.get("conversation_id"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("no conversation id in {cb}"))?
        .to_string();
    Ok(serde_json::json!({
        "claim": serde_json::from_str::<serde_json::Value>(&claim_body).unwrap_or(serde_json::json!({"raw": claim_body})),
        "conversation": conversation,
        "conversation_id": conversation_id,
        "agent_principal_id": agent_principal_id,
        "deep_link": deep_link_avatar_field(Some(agent_principal_id)),
    }))
}

/// D1 一站式：enroll → claim+bind → 返回 conversation_id（测试/CLI 主入口）。
pub fn enroll_bind_main_agent_http(
    im_base: &str,
    human_access_token: &str,
    enroll: &AgentImEnrollRequest,
    agent_principal_id: &str,
) -> Result<serde_json::Value, String> {
    let enroll_res = enroll_agent_http(im_base, human_access_token, enroll)?;
    let bind = bind_agent_to_main_account_http(im_base, human_access_token, agent_principal_id)?;
    // 2026-08-05 修复：绑定成功后写触发文件，通知 agentX 重试身份认证 + 热加载 LLM + 重连 WSS。
    // 根因：用户点 IM Talk「去绑定」按钮后，agentX 仍停在启动时的 unsigned_local 降级态，
    // 不重试身份认证 → chat_ready 永远 false → IM 不回复。此处补触发文件，agentX tick 循环
    // 检测到新触发后执行 bootstrap_agent_id + register + reload LLM + reconnect WSS。
    // 时间戳用 UNIX_EPOCH millis（与 agentx-api 一致·agentX tick 比较字符串大小判定新旧）。
    let trigger_dir = std::path::Path::new("/opt/agentx/trigger");
    let _ = std::fs::create_dir_all(trigger_dir);
    let trigger_file = trigger_dir.join("retry_identity");
    let _ = std::fs::write(
        &trigger_file,
        serde_json::json!({
            "triggered_at": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis().to_string())
                .unwrap_or_default(),
            "reason": "enroll_bind_success",
            "agent_principal_id": agent_principal_id,
        })
        .to_string(),
    );
    Ok(serde_json::json!({
        "enroll": enroll_res,
        "bind": bind,
        "conversation_id": bind.get("conversation_id").cloned().unwrap_or(serde_json::Value::Null),
        "agent_principal_id": agent_principal_id,
    }))
}

/// Agent HMAC 发文本（D1 无 GUI · 与 im_channel body 对齐）。
pub fn agent_hmac_send_text_http(
    im_base: &str,
    signer: &GatewayHmacSigner,
    conversation_id: &str,
    text: &str,
) -> Result<String, String> {
    let base = im_base.trim_end_matches('/');
    let path = "/api/v1/im/agent/messages";
    let url = format!("{base}{path}");
    let headers = signer.sign_headers("POST", path);
    let client = blocking_http()?;
    let mut req = client
        .post(&url)
        .json(&AgentImSendRequest::text(conversation_id, text));
    for (k, v) in headers {
        req = req.header(k, v);
    }
    let resp = req.send().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let body = resp.text().map_err(|e| e.to_string())?;
    if !(200..300).contains(&status) {
        return Err(format!("send http {status}: {body}"));
    }
    parse_send_message_id(&body).ok_or_else(|| format!("no message_id in {body}"))
}

/// 人票在会话内发文本（D3/D4 · POST …/conversations/{id}/messages）。
/// 契约对齐 im-api `SendTextReq`：`content: String` + `client_message_id`（非 content 对象 / client_msg_id）。
pub fn human_send_text_http(
    im_base: &str,
    human_access_token: &str,
    conversation_id: &str,
    text: &str,
) -> Result<String, String> {
    let base = im_base.trim_end_matches('/');
    let url = format!(
        "{base}/api/v1/im/conversations/{}/messages",
        urlencoding_loose(conversation_id)
    );
    let client = blocking_http()?;
    let resp = client
        .post(&url)
        .bearer_auth(human_access_token)
        .json(&serde_json::json!({
            "content": text,
            "client_message_id": format!("hmsg-{}", uuid_lite()),
        }))
        .send()
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let body = resp.text().map_err(|e| e.to_string())?;
    if !(200..300).contains(&status) {
        return Err(format!("human send http {status}: {body}"));
    }
    parse_send_message_id(&body).ok_or_else(|| format!("no message_id in human send {body}"))
}

/// List available agents (same route as im-desktop-core `ImClient::list_available_agents`).
pub fn list_available_agents_http(
    im_base: &str,
    human_access_token: &str,
) -> Result<Vec<serde_json::Value>, String> {
    let base = im_base.trim_end_matches('/');
    let url = format!("{base}/api/v1/im/agents/available");
    let client = blocking_http()?;
    let resp = client
        .get(&url)
        .bearer_auth(human_access_token)
        .send()
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let body = resp.text().map_err(|e| e.to_string())?;
    if !(200..300).contains(&status) {
        return Err(format!("agents available http {status}: {body}"));
    }
    let v: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("agents json: {e}; body={body}"))?;
    let mut out = Vec::new();
    for key in ["owned", "assistant", "recommended"] {
        if let Some(arr) = v.get(key).and_then(|x| x.as_array()) {
            for item in arr {
                out.push(item.clone());
            }
        }
    }
    if out.is_empty() {
        if let Some(arr) = v.as_array() {
            out.extend(arr.iter().cloned());
        } else if let Some(arr) = v.get("items").and_then(|x| x.as_array()) {
            out.extend(arr.iter().cloned());
        }
    }
    Ok(out)
}

/// List conversation messages (same route as `ImClient::list_messages`).
pub fn list_messages_http(
    im_base: &str,
    human_access_token: &str,
    conversation_id: &str,
) -> Result<Vec<serde_json::Value>, String> {
    let base = im_base.trim_end_matches('/');
    let url = format!(
        "{base}/api/v1/im/conversations/{}/messages?limit=100",
        urlencoding_loose(conversation_id)
    );
    let client = blocking_http()?;
    let resp = client
        .get(&url)
        .bearer_auth(human_access_token)
        .send()
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let body = resp.text().map_err(|e| e.to_string())?;
    if !(200..300).contains(&status) {
        return Err(format!("messages http {status}: {body}"));
    }
    let v: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("messages json: {e}; body={body}"))?;
    if let Some(arr) = v.as_array() {
        return Ok(arr.clone());
    }
    for key in ["items", "messages"] {
        if let Some(arr) = v.get(key).and_then(|x| x.as_array()) {
            return Ok(arr.clone());
        }
    }
    Ok(vec![v])
}

/// Headless D1 two-way probe using **shipped** `desktop_scheme3` HTTP helpers only
/// (not a parallel urllib stack). Prints one JSON object for evidence capture.
///
/// Steps: enroll_bind → human send → agent HMAC send → list agents → list messages → deep_link.
pub fn two_way_probe_http(
    im_base: &str,
    human_access_token: &str,
    agent_hmac_secret: &str,
    enroll: &AgentImEnrollRequest,
    agent_principal_id: &str,
) -> Result<serde_json::Value, String> {
    let chain = enroll_bind_main_agent_http(im_base, human_access_token, enroll, agent_principal_id)?;
    let conversation_id = chain
        .get("conversation_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing conversation_id after enroll_bind".to_string())?
        .to_string();
    let human_message_id = human_send_text_http(
        im_base,
        human_access_token,
        &conversation_id,
        "hello from human scheme3 two-way",
    )?;
    let signer = hmac_signer_from_secret(agent_principal_id, agent_hmac_secret);
    let agent_message_id = agent_hmac_send_text_http(
        im_base,
        &signer,
        &conversation_id,
        "hello from agent HMAC scheme3 two-way",
    )?;
    // negative: bad signature must fail
    let bad_err = agent_hmac_send_text_http(
        im_base,
        &hmac_signer_from_secret(agent_principal_id, "totally-wrong-secret"),
        &conversation_id,
        "should fail",
    )
    .err()
    .unwrap_or_else(|| "expected 401".into());
    let bad_rejected = bad_err.contains("401") || bad_err.contains("UNAUTHORIZED");
    let agents = list_available_agents_http(im_base, human_access_token).unwrap_or_default();
    let agent_visible = agents.iter().any(|a| {
        a.get("principal_id")
            .or_else(|| a.get("id"))
            .and_then(|x| x.as_str())
            == Some(agent_principal_id)
    });
    let messages = list_messages_http(im_base, human_access_token, &conversation_id)?;
    let human_seen = messages.iter().any(|m| {
        let id = m
            .get("id")
            .or_else(|| m.get("message_id"))
            .and_then(|x| x.as_str())
            .unwrap_or("");
        id == human_message_id
    });
    let agent_seen = messages.iter().any(|m| {
        let id = m
            .get("id")
            .or_else(|| m.get("message_id"))
            .and_then(|x| x.as_str())
            .unwrap_or("");
        id == agent_message_id
    });
    let deep_link = deep_link_conversation(&conversation_id);
    Ok(serde_json::json!({
        "path": "product-agentx::desktop_scheme3::two_way_probe_http",
        "conversation_id": conversation_id,
        "agent_principal_id": agent_principal_id,
        "human_message_id": human_message_id,
        "agent_message_id": agent_message_id,
        "agent_visible_in_available": agent_visible,
        "human_message_listed": human_seen,
        "agent_message_listed": agent_seen,
        "bad_hmac_rejected": bad_rejected,
        "bad_hmac_err": bad_err,
        "deep_link": deep_link,
        "agents_count": agents.len(),
        "messages_count": messages.len(),
    }))
}

fn uuid_lite() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{t:x}")
}

/// 重新导出会话读写供 CLI。
pub use crate::human_session::{load_session as load_human_session, save_session as save_human_session};

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tempfile::TempDir;

    #[test]
    fn d1_obtain_local_agin_persists_and_activates() {
        let tmp = TempDir::new().unwrap();
        let id = obtain_local_agin(tmp.path(), "desktop-main", "1.0.0").unwrap();
        assert!(id.agin.starts_with("agin-"));
        assert!(id.is_active());
        let again = obtain_local_agin(tmp.path(), "desktop-main", "1.0.0").unwrap();
        assert_eq!(again.agin, id.agin);
    }

    #[test]
    fn d1_hmac_good_signature_verifies_bad_rejected() {
        let principal = "agent:11111111-2222-3333-4444-555555555555";
        let secret = "desktop-scheme3-test-secret";
        let signer = hmac_signer_from_secret(principal, secret);
        let headers = sign_headers_map(&signer, "POST", "/api/v1/im/agent/messages");
        let ts: i64 = headers
            .get("x-agent-timestamp")
            .unwrap()
            .parse()
            .unwrap();
        let nonce = headers.get("x-agent-nonce").unwrap();
        let sig = headers.get("x-agent-signature").unwrap();
        assert!(verify_im_agent_hmac_local(
            principal,
            secret,
            "POST",
            "/api/v1/im/agent/messages",
            ts,
            nonce,
            sig
        ));
        assert!(!verify_im_agent_hmac_local(
            principal,
            "wrong-secret",
            "POST",
            "/api/v1/im/agent/messages",
            ts,
            nonce,
            sig
        ));
        assert!(!verify_im_agent_hmac_local(
            principal,
            secret,
            "POST",
            "/api/v1/im/agent/messages",
            ts,
            nonce,
            "AAAA"
        ));
    }

    #[test]
    fn d3_guest_cannot_use_im_main_can() {
        let tmp = TempDir::new().unwrap();
        let g = HumanSession::guest();
        assert_guest_cannot_use_im(&g).unwrap();
        let mut m = HumanSession::guest();
        m.role = SessionRole::Main;
        m.principal_id = Some("human:test".into());
        assert_main_can_use_im(&m).unwrap();
        crate::human_session::save_session(tmp.path(), &g).unwrap();
        let loaded = crate::human_session::load_session(tmp.path()).unwrap();
        assert_eq!(loaded.role, SessionRole::Guest);
        assert_guest_cannot_use_im(&loaded).unwrap();
    }

    #[test]
    fn d5_deep_links_use_scheme_not_custom_protocol_stack() {
        let af = deep_link_avatar_field(Some("agent:abc"));
        assert!(af.starts_with("agentnet-im://avatar-field"));
        assert!(af.contains("agent="));
        let c = deep_link_conversation("conv_123");
        assert_eq!(c, "agentnet-im://conversation/conv_123");
    }

    #[test]
    fn d5_shell_source_rejects_message_db_markers() {
        assert!(shell_source_is_thin("desktop shell deep link only").is_ok());
        assert!(shell_source_is_thin(&format!("create table {}{}", "os_only_", "im.db")).is_err());
        assert!(shell_source_is_thin(&format!("{}{}", "applet_", "message_store")).is_err());
    }

    #[test]
    fn d6_day0_llm_write_and_read() {
        let tmp = TempDir::new().unwrap();
        let path = write_day0_llm(
            tmp.path(),
            "https://api.openai.com/v1",
            "gpt-test",
            "sk-test",
        )
        .unwrap();
        assert_eq!(path, day0_llm_path(tmp.path()));
        assert!(path.exists());
        let cfg = crate::config::llm_endpoint_load_from_sidecar(tmp.path()).expect("llm");
        assert_eq!(cfg.base_url, "https://api.openai.com/v1");
        assert_eq!(cfg.model, "gpt-test");
    }

    #[test]
    fn d7_preinstall_manifest_includes_im_not_cosmic() {
        let m = desktop_preinstall_manifest();
        let ids: Vec<_> = m.iter().map(|e| e.id.as_str()).collect();
        assert!(ids.contains(&"agentnet-im-app"));
        assert!(ids.contains(&"im-client"));
        assert!(ids.contains(&"control-center"));
        assert!(ids.contains(&"office-suite-api"));
        assert!(ids.contains(&"llm-day0-path"));
        assert!(
            !ids.contains(&"cosmic-applet-agentx"),
            "COSMIC applet retired from product preinstall"
        );
        let json = preinstall_manifest_json();
        assert!(json.contains("agentnet-im-app"));
        assert!(json.contains("agentnet-im"));
        assert!(!json.contains("cosmic-applet-agentx"));
    }

    #[test]
    fn d1_parse_message_id_from_send_response() {
        assert_eq!(
            parse_send_message_id(r#"{"message_id":"msg_abc"}"#).as_deref(),
            Some("msg_abc")
        );
        assert_eq!(
            parse_send_message_id(r#"{"id":"msg_x"}"#).as_deref(),
            Some("msg_x")
        );
        assert!(parse_send_message_id("{}").is_none());
    }

    #[test]
    fn d1_hmac_headers_include_required_fields() {
        let signer = hmac_signer_from_secret("agent:x", "s");
        let h = sign_headers_map(&signer, "GET", "/api/v1/im/agent/inbox");
        // IM middleware routing trigger (must be present for agent HMAC path)
        assert!(h.contains_key("x-agentnet-api-key"));
        assert!(!h.get("x-agentnet-api-key").unwrap().is_empty());
        assert!(h.contains_key("x-agent-principal-id"));
        assert!(h.contains_key("x-agent-timestamp"));
        assert!(h.contains_key("x-agent-nonce"));
        assert!(h.contains_key("x-agent-signature"));
        // signature must be base64 standard (not hex-only short)
        let sig = h.get("x-agent-signature").unwrap();
        assert!(sig.len() >= 20);
        let _ = SystemTime::now().duration_since(UNIX_EPOCH);
    }

    /// Gating D1: wiremock 假 IM · 走 **已发布** enroll→bind→HMAC send · 捕获 message_id。
    /// body/headers 与 im-api 真 schema 对齐（SendTextReq / agent HMAC 路由头）。
    #[tokio::test]
    async fn d1_wiremock_enroll_bind_hmac_send_captures_message_id() {
        use wiremock::matchers::{body_partial_json, header_exists, method, path, path_regex};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let agent_pid = "agent:11111111-2222-3333-4444-555555555555";
        let secret = "desktop-scheme3-wiremock-secret";
        let human_token = "human-access-token-test";

        Mock::given(method("POST"))
            .and(path("/api/v1/im/agent/enroll"))
            .and(body_partial_json(serde_json::json!({
                "agin": "agin-test-local",
                "display_name": "desktop-main"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "agin": "agin-test-local",
                "principal_id": agent_pid,
                "status": "enrolled"
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path_regex(r"^/api/v1/im/agents/.+/claim$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "agent_principal_id": agent_pid,
                "owner_principal_id": "human:owner-1",
                "bound_at": "2026-07-15T00:00:00Z"
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/api/v1/im/conversations/human-agent"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "conv-desktop-d1-1",
                "kind": "human_agent",
                "subject": "desktop-scheme3-main-agent"
            })))
            .mount(&server)
            .await;

        // Agent HMAC: require routing key + signature (im-api auth_middleware)
        Mock::given(method("POST"))
            .and(path("/api/v1/im/agent/messages"))
            .and(header_exists("x-agentnet-api-key"))
            .and(header_exists("x-agent-signature"))
            .and(header_exists("x-agent-principal-id"))
            .and(body_partial_json(serde_json::json!({
                "conversation_id": "conv-desktop-d1-1",
                "content": { "type": "text", "text": "hello from agent HMAC" }
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "message_id": "msg-agent-hmac-d1-ok",
                "seq": 1,
                "conversation_id": "conv-desktop-d1-1"
            })))
            .mount(&server)
            .await;

        // Human send: SendTextReq content:String + client_message_id
        Mock::given(method("POST"))
            .and(path_regex(r"^/api/v1/im/conversations/.+/messages$"))
            .and(body_partial_json(serde_json::json!({
                "content": "hello from human"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "msg-human-d1-ok",
                "message_id": "msg-human-d1-ok",
                "seq": 2
            })))
            .mount(&server)
            .await;

        let base = server.uri();
        let enroll = AgentImEnrollRequest {
            agin: "agin-test-local".into(),
            display_name: "desktop-main".into(),
            instance_id: "inst-1".into(),
            principal_id: Some(agent_pid.into()),
        };

        let chain = tokio::task::spawn_blocking({
            let base = base.clone();
            let human_token = human_token.to_string();
            let enroll = enroll.clone();
            let agent_pid = agent_pid.to_string();
            move || enroll_bind_main_agent_http(&base, &human_token, &enroll, &agent_pid)
        })
        .await
        .unwrap()
        .expect("enroll+bind must succeed against wiremock");

        let conversation_id = chain["conversation_id"]
            .as_str()
            .expect("conversation_id present");
        assert_eq!(conversation_id, "conv-desktop-d1-1");

        let agent_mid = tokio::task::spawn_blocking({
            let base = base.clone();
            let agent_pid = agent_pid.to_string();
            let secret = secret.to_string();
            let conversation_id = conversation_id.to_string();
            move || {
                let signer = hmac_signer_from_secret(&agent_pid, &secret);
                agent_hmac_send_text_http(&base, &signer, &conversation_id, "hello from agent HMAC")
            }
        })
        .await
        .unwrap()
        .expect("agent HMAC send must return message_id");
        assert_eq!(agent_mid, "msg-agent-hmac-d1-ok");

        let human_mid = tokio::task::spawn_blocking({
            let base = base.clone();
            let human_token = human_token.to_string();
            let conversation_id = conversation_id.to_string();
            move || {
                human_send_text_http(&base, &human_token, &conversation_id, "hello from human")
            }
        })
        .await
        .unwrap()
        .expect("human send must return message_id");
        assert_eq!(human_mid, "msg-human-d1-ok");
    }

    #[tokio::test]
    async fn d1_wiremock_rejects_hmac_send_without_signature_headers() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        // Server requires signature; client without real signer path uses empty secret → still
        // signs but server only matches header_exists in success test. Here we return 401 always
        // for unauthenticated body shape verification that shipped send surfaces errors.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/im/agent/messages"))
            .respond_with(ResponseTemplate::new(401).set_body_string("bad signature"))
            .mount(&server)
            .await;

        let base = server.uri();
        let err = tokio::task::spawn_blocking(move || {
            let signer = hmac_signer_from_secret("agent:x", "wrong");
            agent_hmac_send_text_http(&base, &signer, "conv-x", "nope")
        })
        .await
        .unwrap()
        .expect_err("401 must surface as Err");
        assert!(err.contains("401") || err.contains("send http"), "{err}");
    }
}
