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

/// D1 出站消息 body（agent HMAC 路径）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentImSendRequest {
    pub conversation_id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_msg_id: Option<String>,
}

/// D1 登记请求（人 session 认领 / 绑定用，或 agent 自报 AGIN）。
#[derive(Debug, Clone, Serialize, Deserialize)]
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
            id: "cosmic-applet-agentx".into(),
            path: "/usr/bin/cosmic-applet-agentx".into(),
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

// ─── HTTP orchestration (optional live IM) ───────────────────────────────────

/// 人票认领 agent 并确保 human↔agent 会话（调用 IM 既有 claim + conversation API）。
pub fn bind_agent_to_main_account_http(
    im_base: &str,
    human_access_token: &str,
    agent_principal_id: &str,
) -> Result<serde_json::Value, String> {
    let base = im_base.trim_end_matches('/');
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    // claim owner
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
    // ensure conversation (IM 标准路径：POST conversations human-agent)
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
        // 某些实现用不同 path — 仍返回 claim 结果
        return Ok(serde_json::json!({
            "claim": serde_json::from_str::<serde_json::Value>(&claim_body).unwrap_or(serde_json::json!({"raw": claim_body})),
            "conversation_error": {"status": cs, "body": cb},
            "agent_principal_id": agent_principal_id,
        }));
    }
    Ok(serde_json::json!({
        "claim": serde_json::from_str::<serde_json::Value>(&claim_body).unwrap_or(serde_json::json!({"raw": claim_body})),
        "conversation": serde_json::from_str::<serde_json::Value>(&cb).unwrap_or(serde_json::json!({"raw": cb})),
        "agent_principal_id": agent_principal_id,
        "deep_link": deep_link_avatar_field(Some(agent_principal_id)),
    }))
}

/// Agent HMAC 发文本（D1 无 GUI）。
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
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client.post(&url).json(&AgentImSendRequest {
        conversation_id: conversation_id.to_string(),
        text: text.to_string(),
        client_msg_id: Some(format!("cmsg-{}", uuid_lite())),
    });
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
        assert!(shell_source_is_thin("cosmic applet deep link only").is_ok());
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
    fn d7_preinstall_manifest_includes_im_and_applet() {
        let m = desktop_preinstall_manifest();
        let ids: Vec<_> = m.iter().map(|e| e.id.as_str()).collect();
        assert!(ids.contains(&"im-client"));
        assert!(ids.contains(&"cosmic-applet-agentx"));
        assert!(ids.contains(&"llm-day0-path"));
        let json = preinstall_manifest_json();
        assert!(json.contains("agentnet-im"));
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
        assert!(h.contains_key("x-agent-principal-id"));
        assert!(h.contains_key("x-agent-timestamp"));
        assert!(h.contains_key("x-agent-nonce"));
        assert!(h.contains_key("x-agent-signature"));
        // signature must be base64 standard (not hex-only short)
        let sig = h.get("x-agent-signature").unwrap();
        assert!(sig.len() >= 20);
        let _ = SystemTime::now().duration_since(UNIX_EPOCH);
    }
}
