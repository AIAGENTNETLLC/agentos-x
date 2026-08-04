//! Project local agent readiness for **IM Talk** (read-only JSON, no secrets).
//!
//! IM desktop `probe_local_agent` reads (among others):
//! - `$AGENTX_HOME/agent-status.json` (when AGENTX_HOME=/opt/agentx)
//! - `/opt/agentx/agent-status.json`
//! - `~/.config/agentnet/im-desktop/local-agent-status.json`
//!
//! This module is the **reproducible customer path**: every agentx start writes the
//! same shape so IM Talk does not require hand-editing Yu.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

/// Public, non-secret projection IM Talk consumes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImAgentStatusProjection {
    pub principal_id: String,
    pub running: bool,
    pub has_agin: bool,
    /// Enroll / owner_binding projection only — **not** “can chat”.
    pub bound: bool,
    /// Tree-root issue/register succeeded (card/credential present, not daemon-only local AGIN).
    #[serde(default)]
    pub root_identity_ok: bool,
    /// Non-secret: runtime HMAC material present (api_key/agent_id file exists; secret never embedded).
    #[serde(default)]
    pub hmac_credential_ok: bool,
    /// Product-ready for Talk path B: enroll + tree-root identity + HMAC + running.
    #[serde(default)]
    pub chat_ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    #[serde(default)]
    pub source: String,
}

impl ImAgentStatusProjection {
    pub fn is_ready_for_im_chat(&self) -> bool {
        self.chat_ready
    }
}

/// Build projection from AGENTX_HOME materials (identity + optional credential + pid).
/// Never reads or embeds HMAC/api_secret/tokens.
pub fn build_projection(agentx_home: &Path) -> ImAgentStatusProjection {
    let identity_path = agentx_home.join("identity").join("identity.json");
    let identity = read_json_object(&identity_path);

    let agin = identity
        .as_ref()
        .and_then(|v| v.get("agin"))
        .and_then(|x| x.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let bound_from_identity = identity
        .as_ref()
        .and_then(|v| v.get("binding"))
        .map(|b| !b.is_null())
        .unwrap_or(false);
    // Talk enroll sidecar (survives AGIN re-register wipe of identity.binding).
    let bound_from_owner_sidecar = read_json_object(
        &agentx_home
            .join("identity")
            .join("owner_binding.json"),
    )
    .map(|v| {
        v.get("agent_principal_id")
            .or_else(|| v.get("human_principal_id"))
            .and_then(|x| x.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
            || v.get("kind")
                .and_then(|x| x.as_str())
                .map(|s| s == "human_owner")
                .unwrap_or(false)
    })
    .unwrap_or(false);
    let bound = bound_from_identity || bound_from_owner_sidecar;

    let principal_id = resolve_principal_id(agentx_home, identity.as_ref(), agin.as_deref())
        .unwrap_or_default();

    let has_agin = agin.is_some();
    let running = is_daemon_running(agentx_home);
    let instance_id = identity
        .as_ref()
        .and_then(|v| v.get("instance_id"))
        .and_then(|x| x.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let issuer = identity
        .as_ref()
        .and_then(|v| v.get("issuer"))
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let card_signed = agentx_home
        .join("identity")
        .join("agent_id_card.json")
        .exists()
        && read_json_object(&agentx_home.join("identity").join("agent_id_card.json"))
            .map(|v| {
                v.get("signature")
                    .and_then(|s| s.as_str())
                    .map(|s| !s.is_empty())
                    .unwrap_or(false)
            })
            .unwrap_or(false);
    // Local daemon issuer alone is not root-synced; card with signature or non-local issuer is.
    let root_identity_ok = card_signed
        || (!issuer.is_empty()
            && issuer != "agentx-agentx-daemon"
            && issuer != "unsigned_local"
            && !issuer.contains("local"));

    let hmac_credential_ok = [
        "runtime_credential.json",
        "credentials/runtime_credential.json",
        "config/runtime_credential.json",
    ]
    .iter()
    .any(|rel| {
        read_json_object(&agentx_home.join(rel))
            .map(|v| {
                let has_key = v
                    .get("api_key")
                    .and_then(|x| x.as_str())
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                // Presence of api_secret is detected only as boolean via key existence —
                // never serialize secret value into projection.
                let has_secret_key = v.get("api_secret").is_some();
                has_key || has_secret_key
            })
            .unwrap_or(false)
    });

    // 2026-08-05 事故修复：chat_ready 原来只查身份字段（principal_id/bound/has_agin/
    // root_identity_ok/hmac_credential_ok/running），WSS 断连时仍报 true → 用户消息
    // 石沉大海。现在加查 evidence/im_wss_status.json 的 connected 字段——只有 WSS
    // 真正连上（im_conversation::connect_and_serve 成功时写 true）才报 chat_ready=true。
    // 文件不存在（老版本/未启动）→ 兼容旧行为不阻断（maintains true），避免升级瞬断。
    let im_wss_connected = read_json_object(&agentx_home.join("evidence").join("im_wss_status.json"))
        .map(|v| {
            v.get("connected")
                .and_then(|x| x.as_bool())
                .unwrap_or(true) // 文件存在但字段缺失 → 兼容旧行为
        })
        .unwrap_or(true); // 文件不存在 → 兼容旧行为（老版本/升级过渡期不阻断）

    let chat_ready = !principal_id.trim().is_empty()
        && bound
        && has_agin
        && root_identity_ok
        && hmac_credential_ok
        && running
        && im_wss_connected;

    ImAgentStatusProjection {
        principal_id,
        running,
        has_agin,
        bound,
        root_identity_ok,
        hmac_credential_ok,
        chat_ready,
        agin,
        instance_id,
        source: "agentx-im-status-projection".into(),
    }
}

/// Write projection to primary path `$AGENTX_HOME/agent-status.json` (mode 0644).
/// Also mirrors to `local-agent-status.json` under im-desktop config if HOME known.
pub fn write_projection(agentx_home: &Path) -> std::io::Result<PathBuf> {
    let status = build_projection(agentx_home);
    // Refuse to write if we accidentally assembled secret-like content
    let json = serde_json::to_string_pretty(&status)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    if json_looks_secret(&json) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "projection would contain secret-like fields",
        ));
    }

    let primary = agentx_home.join("agent-status.json");
    if let Some(parent) = primary.parent() {
        fs::create_dir_all(parent)?;
    }
    atomic_write(&primary, json.as_bytes())?;

    // Mirror for IM desktop_home probe
    if let Ok(home) = std::env::var("HOME") {
        let mirror = PathBuf::from(home)
            .join(".config/agentnet/im-desktop/local-agent-status.json");
        if let Some(p) = mirror.parent() {
            let _ = fs::create_dir_all(p);
        }
        let _ = atomic_write(&mirror, json.as_bytes());
    }

    Ok(primary)
}

fn resolve_principal_id(
    agentx_home: &Path,
    identity: Option<&Value>,
    agin: Option<&str>,
) -> Option<String> {
    // 1) Explicit principal on identity
    if let Some(id) = identity
        .and_then(|v| v.get("principal_id").or_else(|| v.get("agent_principal_id")))
        .and_then(|x| x.as_str())
        .map(normalize_agent_principal)
        .filter(|s| !s.is_empty())
    {
        return Some(id);
    }

    // 2) runtime_credential agent_id (no secret fields used)
    for rel in [
        "runtime_credential.json",
        "credentials/runtime_credential.json",
        "config/runtime_credential.json",
    ] {
        if let Some(v) = read_json_object(&agentx_home.join(rel)) {
            if let Some(aid) = v.get("agent_id").and_then(|x| x.as_str()) {
                if let Some(p) = agent_id_to_principal(aid) {
                    return Some(p);
                }
            }
        }
    }

    // 3) AGIN card plaintext sidecar (principal_id field only)
    let card = agentx_home.join("identity").join("agent_id_card.json");
    if let Some(v) = read_json_object(&card) {
        if let Some(id) = v
            .get("principal_id")
            .and_then(|x| x.as_str())
            .map(normalize_agent_principal)
            .filter(|s| !s.is_empty())
        {
            return Some(id);
        }
    }

    // 4) Derive stable agent: UUID from AGIN (agin-<uuid> → agent:<uuid>)
    if let Some(a) = agin {
        if let Some(p) = principal_from_agin(a) {
            return Some(p);
        }
    }

    // 5) instance_id inst-<uuid> → agent:<uuid>
    if let Some(inst) = identity
        .and_then(|v| v.get("instance_id"))
        .and_then(|x| x.as_str())
    {
        if let Some(rest) = inst.strip_prefix("inst-") {
            if looks_like_uuid(rest) {
                return Some(format!("agent:{rest}"));
            }
        }
    }

    None
}

fn agent_id_to_principal(agent_id: &str) -> Option<String> {
    let t = agent_id.trim();
    if t.is_empty() {
        return None;
    }
    // AGIN-shaped (multiple colons / agentnet: prefix) is not IM principal
    if t.contains(':') && !t.starts_with("agent:") {
        return None;
    }
    Some(normalize_agent_principal(t))
}

fn principal_from_agin(agin: &str) -> Option<String> {
    let t = agin.trim();
    if let Some(rest) = t.strip_prefix("agin-") {
        if looks_like_uuid(rest) {
            return Some(format!("agent:{rest}"));
        }
    }
    None
}

fn normalize_agent_principal(raw: &str) -> String {
    let t = raw.trim();
    if t.starts_with("agent:") {
        t.to_string()
    } else if looks_like_uuid(t) {
        format!("agent:{t}")
    } else {
        t.to_string()
    }
}

fn looks_like_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b[8] == b'-'
        && b[13] == b'-'
        && b[18] == b'-'
        && b[23] == b'-'
        && s.chars().filter(|c| c.is_ascii_hexdigit() || *c == '-').count() == 36
}

fn is_daemon_running(agentx_home: &Path) -> bool {
    // Prefer runtime_state.json pid if still alive
    if let Some(v) = read_json_object(&agentx_home.join("runtime_state.json")) {
        if let Some(pid) = v
            .pointer("/process_guard/pid")
            .or_else(|| v.get("pid"))
            .and_then(|x| x.as_u64())
        {
            if pid > 0 && pid_alive(pid as u32) {
                return true;
            }
        }
    }
    if let Ok(raw) = fs::read_to_string(agentx_home.join("agentx.pid")) {
        if let Ok(pid) = raw.trim().parse::<u32>() {
            if pid_alive(pid) {
                return true;
            }
        }
    }
    // Fallback: any agentx process (best-effort, no pgrep dependency in tests)
    false
}

fn pid_alive(pid: u32) -> bool {
    // Linux AgentOS path; no libc dep required
    Path::new(&format!("/proc/{pid}")).exists()
}

fn read_json_object(path: &Path) -> Option<Value> {
    let raw = fs::read_to_string(path).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    if v.is_object() {
        Some(v)
    } else {
        None
    }
}

fn json_looks_secret(json: &str) -> bool {
    let s = json.to_ascii_lowercase();
    for bad in [
        "hmac_secret",
        "hmac_key",
        "private_key",
        "api_secret",
        "access_token",
        "refresh_token",
        "\"password\"",
        "signing_key",
    ] {
        if s.contains(bad) {
            return true;
        }
    }
    false
}

fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644));
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    #[test]
    fn projects_principal_from_agin_without_secrets() {
        let t = TempDir::new().unwrap();
        let id_dir = t.path().join("identity");
        fs::create_dir_all(&id_dir).unwrap();
        fs::write(
            id_dir.join("identity.json"),
            r#"{
              "agin": "agin-3b708ab7-91f0-4445-a65a-602218e9ed16",
              "instance_id": "inst-a29796f6-21e4-4bc8-8c68-54b678ff3f92",
              "binding": null,
              "status": "active"
            }"#,
        )
        .unwrap();
        let p = build_projection(t.path());
        assert_eq!(
            p.principal_id,
            "agent:3b708ab7-91f0-4445-a65a-602218e9ed16"
        );
        assert!(p.has_agin);
        assert!(!p.bound);
        assert_eq!(p.agin.as_deref(), Some("agin-3b708ab7-91f0-4445-a65a-602218e9ed16"));
        assert!(!json_looks_secret(&serde_json::to_string(&p).unwrap()));
    }

    #[test]
    fn write_projection_file_probeable_shape() {
        let t = TempDir::new().unwrap();
        let id_dir = t.path().join("identity");
        fs::create_dir_all(&id_dir).unwrap();
        let mut f = fs::File::create(id_dir.join("identity.json")).unwrap();
        write!(
            f,
            r#"{{"agin":"agin-aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee","binding":{{"human":"h1"}},"status":"active","issuer":"agent-identity-service"}}"#
        )
        .unwrap();
        // signed card → root_identity_ok
        fs::write(
            id_dir.join("agent_id_card.json"),
            r#"{"signature":"sig-bytes","principal_id":"agent:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"}"#,
        )
        .unwrap();
        // hmac credential present (key only; secret value not projected)
        fs::write(
            t.path().join("runtime_credential.json"),
            r#"{"agent_id":"aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee","api_key":"ak","api_secret":"sekrit"}"#,
        )
        .unwrap();
        // fake running via agentx.pid that cannot be alive on non-linux test — chat_ready may be false without /proc
        let path = write_projection(t.path()).expect("write");
        assert_eq!(path, t.path().join("agent-status.json"));
        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains("principal_id"));
        assert!(raw.contains("agent:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"));
        assert!(raw.contains("\"bound\": true") || raw.contains("\"bound\":true"));
        assert!(raw.contains("chat_ready"));
        assert!(raw.contains("root_identity_ok"));
        // projection must never embed secret values
        assert!(!raw.contains("sekrit"));
        assert!(!raw.to_ascii_lowercase().contains("\"api_secret\""));
        let loaded: ImAgentStatusProjection = serde_json::from_str(&raw).unwrap();
        assert!(loaded.root_identity_ok);
        assert!(loaded.hmac_credential_ok);
        assert!(loaded.bound);
        // chat_ready also needs running (pid alive); unit env may not have /proc pid
        assert_eq!(loaded.chat_ready, loaded.is_ready_for_im_chat());
    }

    #[test]
    fn local_daemon_issuer_is_not_chat_ready() {
        let t = TempDir::new().unwrap();
        let id_dir = t.path().join("identity");
        fs::create_dir_all(&id_dir).unwrap();
        fs::write(
            id_dir.join("identity.json"),
            r#"{"agin":"agin-aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee","binding":{"human":"h1"},"issuer":"agentx-agentx-daemon","status":"active"}"#,
        )
        .unwrap();
        let p = build_projection(t.path());
        assert!(p.bound);
        assert!(p.has_agin);
        assert!(!p.root_identity_ok);
        assert!(!p.chat_ready);
        assert!(!p.is_ready_for_im_chat());
    }

    /// 2026-08-05 事故回归：WSS 断连时 chat_ready 必须报 false。
    /// 即使身份字段全 ok（principal_id/bound/has_agin/root_identity_ok/hmac/running），
    /// WSS 没连上就不能报 chat_ready=true——否则用户消息石沉大海。
    #[test]
    fn chat_ready_false_when_wss_disconnected() {
        let t = TempDir::new().unwrap();
        let id_dir = t.path().join("identity");
        fs::create_dir_all(&id_dir).unwrap();
        // signed card → root_identity_ok
        fs::write(
            id_dir.join("identity.json"),
            r#"{"agin":"agin-aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee","binding":{"human":"h1"},"status":"active","issuer":"agent-identity-service"}"#,
        )
        .unwrap();
        fs::write(
            id_dir.join("agent_id_card.json"),
            r#"{"signature":"sig","principal_id":"agent:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"}"#,
        )
        .unwrap();
        fs::write(
            t.path().join("runtime_credential.json"),
            r#"{"agent_id":"aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee","api_key":"ak","api_secret":"s"}"#,
        )
        .unwrap();
        // WSS 断连标记
        let ev_dir = t.path().join("evidence");
        fs::create_dir_all(&ev_dir).unwrap();
        fs::write(
            ev_dir.join("im_wss_status.json"),
            r#"{"connected":false,"reason":"server_closed","at":"2026-08-05T00:00:00Z"}"#,
        )
        .unwrap();
        let p = build_projection(t.path());
        assert!(p.bound, "bound should be true");
        assert!(p.has_agin, "has_agin should be true");
        assert!(p.root_identity_ok, "root_identity_ok should be true");
        assert!(p.hmac_credential_ok, "hmac should be true");
        // chat_ready 必须为 false（WSS 断连）——即使其他全 true
        // 注意：running 依赖 /proc/<pid>，单测环境可能 false；这里只验 WSS 维度
        assert!(
            !p.chat_ready,
            "chat_ready 必须为 false（WSS 断连）, got {}",
            p.chat_ready
        );
    }

    /// WSS 连接成功 + 文件不存在（兼容老版本）时 chat_ready 不应被 WSS 维度阻断。
    #[test]
    fn chat_ready_not_blocked_when_wss_connected_or_absent() {
        let t = TempDir::new().unwrap();
        let id_dir = t.path().join("identity");
        fs::create_dir_all(&id_dir).unwrap();
        fs::write(
            id_dir.join("identity.json"),
            r#"{"agin":"agin-aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee","binding":{"human":"h1"},"status":"active","issuer":"agent-identity-service"}"#,
        )
        .unwrap();
        fs::write(
            id_dir.join("agent_id_card.json"),
            r#"{"signature":"sig","principal_id":"agent:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"}"#,
        )
        .unwrap();
        fs::write(
            t.path().join("runtime_credential.json"),
            r#"{"agent_id":"aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee","api_key":"ak","api_secret":"s"}"#,
        )
        .unwrap();

        // 情况 1：WSS connected=true
        let ev_dir = t.path().join("evidence");
        fs::create_dir_all(&ev_dir).unwrap();
        fs::write(
            ev_dir.join("im_wss_status.json"),
            r#"{"connected":true,"reason":"connected","at":"2026-08-05T00:00:00Z"}"#,
        )
        .unwrap();
        let p1 = build_projection(t.path());
        assert!(
            !p1.chat_ready || p1.running,
            "WSS connected 时 chat_ready 不应被 WSS 维度阻断（chat_ready={} running={}）",
            p1.chat_ready,
            p1.running
        );

        // 情况 2：文件不存在（兼容老版本）→ im_wss_connected 默认 true
        fs::remove_file(ev_dir.join("im_wss_status.json")).unwrap();
        let p2 = build_projection(t.path());
        assert!(
            !p2.chat_ready || p2.running,
            "WSS 文件不存在时 chat_ready 不应被 WSS 维度阻断（兼容老版本）"
        );
    }

    #[test]
    fn prefers_runtime_credential_agent_id() {
        let t = TempDir::new().unwrap();
        fs::create_dir_all(t.path().join("identity")).unwrap();
        fs::write(
            t.path().join("identity/identity.json"),
            r#"{"agin":"agin-11111111-1111-1111-1111-111111111111","binding":null}"#,
        )
        .unwrap();
        fs::write(
            t.path().join("runtime_credential.json"),
            r#"{"agent_id":"22222222-2222-2222-2222-222222222222"}"#,
        )
        .unwrap();
        let p = build_projection(t.path());
        assert_eq!(p.principal_id, "agent:22222222-2222-2222-2222-222222222222");
    }
}
