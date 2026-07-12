//! AgentOS X 人会话：主账号 / 访客（kent 产品真源 2026-07-12）。
//!
//! - **主账号**：网站邮箱+密码 → **只**调 IM `POST /api/v1/im/auth/account-login`。
//! - **访客**：无密码；可用网络/系统/SSH；**找不到** IM 与 Office。
//! - **Office（主账号）**：可见；未付费 locked，付费/本机 license 后 unlocked。
//! - 禁止本机密码表；密码不写日志、不写盘明文（可选 remember 不在本模块）。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// 默认 IM API 基址（可被 `AGENTX_IM_API_BASE` / `IM_API_BASE_URL` 覆盖）。
pub const DEFAULT_IM_API_BASE: &str = "https://im.aiagentnet.cloud";

/// 会话角色：一机两位。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionRole {
    /// 访客：无网站身份；系统/网络可用；IM/Office 不可见。
    Guest,
    /// 主账号：网站身份经 IM account-login；IM 可用；Office 可见锁态。
    Main,
}

impl SessionRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Guest => "guest",
            Self::Main => "main",
        }
    }
}

/// 产品面可见性（给启动器 / 导航 / API 用）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductVisibility {
    pub role: SessionRole,
    /// IM：主账号 true；访客 false（找不到）。
    pub im_visible: bool,
    pub im_usable: bool,
    /// Office：主账号 visible=true；访客 false。
    pub office_visible: bool,
    /// Office 是否已解锁（付费/license）；主账号未付费时 false 但 visible true。
    pub office_usable: bool,
    /// 锁态文案键（主账号未解锁时给 UI）。
    pub office_lock_reason: Option<String>,
}

/// 本机持久会话（0600 JSON）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HumanSession {
    pub role: SessionRole,
    /// 主账号：IM principal_id（如 human:… 或 IM 返回的 id）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// IM refresh / session（不入日志）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// 树根/OIDC operator 票（跨服务）；IM account-login 可能返回。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator_session_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    pub updated_at: DateTime<Utc>,
    /// 本机探测：Office 是否已解锁（license.dat / 显式标记）。
    #[serde(default)]
    pub office_unlocked: bool,
}

impl HumanSession {
    pub fn guest() -> Self {
        Self {
            role: SessionRole::Guest,
            principal_id: None,
            email: None,
            session_id: None,
            refresh_token: None,
            operator_session_token: None,
            access_token: None,
            updated_at: Utc::now(),
            office_unlocked: false,
        }
    }

    pub fn visibility(&self) -> ProductVisibility {
        match self.role {
            SessionRole::Guest => ProductVisibility {
                role: SessionRole::Guest,
                im_visible: false,
                im_usable: false,
                office_visible: false,
                office_usable: false,
                office_lock_reason: None,
            },
            SessionRole::Main => {
                let unlocked = self.office_unlocked;
                ProductVisibility {
                    role: SessionRole::Main,
                    im_visible: true,
                    im_usable: true,
                    office_visible: true,
                    office_usable: unlocked,
                    office_lock_reason: if unlocked {
                        None
                    } else {
                        Some("office_locked_purchase_required".into())
                    },
                }
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HumanSessionError {
    #[error("io: {0}")]
    Io(String),
    #[error("serialize: {0}")]
    Serde(String),
    #[error("im login failed: {0}")]
    ImLogin(String),
    #[error("im http {status}: {body}")]
    ImHttp { status: u16, body: String },
    #[error("not main session")]
    NotMain,
    #[error("network or im unreachable: {0}")]
    Network(String),
}

fn session_path(home: &Path) -> PathBuf {
    home.join("human_session.json")
}

/// 读会话；文件不存在 → Guest。
pub fn load_session(home: &Path) -> Result<HumanSession, HumanSessionError> {
    let path = session_path(home);
    if !path.exists() {
        return Ok(HumanSession::guest());
    }
    let data = fs::read_to_string(&path).map_err(|e| HumanSessionError::Io(e.to_string()))?;
    serde_json::from_str(&data).map_err(|e| HumanSessionError::Serde(e.to_string()))
}

/// 原子写 0600。
pub fn save_session(home: &Path, session: &HumanSession) -> Result<(), HumanSessionError> {
    fs::create_dir_all(home).map_err(|e| HumanSessionError::Io(e.to_string()))?;
    let path = session_path(home);
    let tmp = home.join("human_session.json.tmp");
    let json = serde_json::to_string_pretty(session)
        .map_err(|e| HumanSessionError::Serde(e.to_string()))?;
    {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| HumanSessionError::Io(e.to_string()))?;
        f.write_all(json.as_bytes())
            .map_err(|e| HumanSessionError::Io(e.to_string()))?;
        f.sync_all()
            .map_err(|e| HumanSessionError::Io(e.to_string()))?;
    }
    fs::rename(&tmp, &path).map_err(|e| HumanSessionError::Io(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// 切访客（清主账号凭据 + device credential）。
pub fn switch_to_guest(home: &Path) -> Result<HumanSession, HumanSessionError> {
    crate::root_session::clear_device_pair(home);
    let s = HumanSession::guest();
    save_session(home, &s)?;
    Ok(s)
}

/// 解析 IM API base（无尾斜杠）。
pub fn im_api_base() -> String {
    std::env::var("AGENTX_IM_API_BASE")
        .or_else(|_| std::env::var("IM_API_BASE_URL"))
        .unwrap_or_else(|_| DEFAULT_IM_API_BASE.to_string())
        .trim_end_matches('/')
        .to_string()
}

/// IM account-login 响应（字段兼容 IM 客户端）。
#[derive(Debug, Deserialize)]
pub struct ImAccountLoginResponse {
    pub principal_id: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub operator_session_token: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

/// 探测本机 Office 是否已解锁。
///
/// 顺序：env → `/etc/agentx/office/license.dat` → `$AGENTX_HOME/office/unlocked.flag`
/// → 可选 `AGENTX_OFFICE_ENTITLEMENT_URL` + Bearer 拉 JSON `{ "office_unlocked": true }`。
pub fn probe_office_unlocked() -> bool {
    probe_office_unlocked_in_home(None)
}

/// 同 [`probe_office_unlocked`]，可指定 home（拉 entitlement 时用 session bearer）。
pub fn probe_office_unlocked_in_home(home: Option<&Path>) -> bool {
    if std::env::var("AGENTX_OFFICE_UNLOCKED")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        return true;
    }
    let license = Path::new("/etc/agentx/office/license.dat");
    if license.is_file() {
        if let Ok(meta) = fs::metadata(license) {
            if meta.len() > 0 {
                return true;
            }
        }
    }
    if let Some(h) = home {
        let flag = h.join("office/unlocked.flag");
        if flag.is_file() {
            return true;
        }
        // 在线探测（可选·配置了 URL 才打）
        if let Ok(url) = std::env::var("AGENTX_OFFICE_ENTITLEMENT_URL") {
            if !url.trim().is_empty() {
                if let Ok(sess) = load_session(h) {
                    if let Some(bearer) = sess
                        .access_token
                        .as_deref()
                        .or(sess.operator_session_token.as_deref())
                    {
                        if let Ok(client) = reqwest::blocking::Client::builder()
                            .timeout(std::time::Duration::from_secs(8))
                            .build()
                        {
                            if let Ok(resp) = client.get(url.trim()).bearer_auth(bearer).send() {
                                if resp.status().is_success() {
                                    if let Ok(v) = resp.json::<serde_json::Value>() {
                                        if v.get("office_unlocked")
                                            .and_then(|x| x.as_bool())
                                            == Some(true)
                                            || v.get("entitled").and_then(|x| x.as_bool())
                                                == Some(true)
                                        {
                                            let _ = write_office_unlocked_flag(h, true);
                                            return true;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    false
}

/// 写/清本机 office 开权标记（网站付费回调或运维写入；非密码）。
pub fn write_office_unlocked_flag(home: &Path, unlocked: bool) -> Result<(), HumanSessionError> {
    let dir = home.join("office");
    fs::create_dir_all(&dir).map_err(|e| HumanSessionError::Io(e.to_string()))?;
    let flag = dir.join("unlocked.flag");
    if unlocked {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&flag)
            .map_err(|e| HumanSessionError::Io(e.to_string()))?;
        f.write_all(b"1\n")
            .map_err(|e| HumanSessionError::Io(e.to_string()))?;
    } else if flag.exists() {
        fs::remove_file(&flag).map_err(|e| HumanSessionError::Io(e.to_string()))?;
    }
    Ok(())
}

/// 主账号登录：只打 IM account-login；成功后写 Main 会话。
pub fn login_main_with_im(
    home: &Path,
    email: &str,
    password: &str,
) -> Result<HumanSession, HumanSessionError> {
    let email = email.trim();
    if email.is_empty() || password.is_empty() {
        return Err(HumanSessionError::ImLogin(
            "email and password required".into(),
        ));
    }
    let base = im_api_base();
    let url = format!("{base}/api/v1/im/auth/account-login");
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| HumanSessionError::Network(e.to_string()))?;
    let resp = client
        .post(&url)
        .json(&serde_json::json!({
            "email": email,
            "password": password,
        }))
        .send()
        .map_err(|e| HumanSessionError::Network(e.to_string()))?;
    let status = resp.status().as_u16();
    let text = resp
        .text()
        .map_err(|e| HumanSessionError::Network(e.to_string()))?;
    if !(200..300).contains(&status) {
        // 不回显 body 里可能的敏感信息过长；截断
        let body = text.chars().take(400).collect::<String>();
        return Err(HumanSessionError::ImHttp { status, body });
    }
    let parsed: ImAccountLoginResponse = serde_json::from_str(&text).map_err(|e| {
        HumanSessionError::ImLogin(format!("decode login response: {e}"))
    })?;
    if let Some(code) = parsed.error_code.as_ref().filter(|c| !c.is_empty()) {
        return Err(HumanSessionError::ImLogin(format!(
            "im error_code={code} msg={}",
            parsed.message.as_deref().or(parsed.error.as_deref()).unwrap_or("")
        )));
    }
    if parsed.principal_id.trim().is_empty() {
        return Err(HumanSessionError::ImLogin(
            "login response missing principal_id".into(),
        ));
    }
    let operator = parsed.operator_session_token.clone().filter(|s| !s.is_empty());
    let platform = std::env::var("AGENTX_DEVICE_PLATFORM").unwrap_or_else(|_| {
        if cfg!(target_os = "macos") {
            "macos".into()
        } else if cfg!(target_os = "windows") {
            "windows".into()
        } else {
            "linux".into()
        }
    });
    // SESSION_DEVICE：operator 票 → device → session access（best-effort，树根不可达不破登录）
    let root_access = crate::root_session::establish_root_session_after_login(
        home,
        operator.as_deref(),
        Some(parsed.principal_id.as_str()),
        &platform,
        "agentx",
    );
    let access = root_access
        .or(operator.clone())
        .or(parsed.access_token.clone())
        .or(parsed.token.clone())
        .filter(|s| !s.is_empty());
    let session = HumanSession {
        role: SessionRole::Main,
        principal_id: Some(parsed.principal_id),
        email: Some(email.to_string()),
        session_id: parsed.session_id,
        refresh_token: parsed.refresh_token,
        operator_session_token: operator,
        access_token: access,
        updated_at: Utc::now(),
        office_unlocked: probe_office_unlocked_in_home(Some(home)),
    };
    save_session(home, &session)?;
    Ok(session)
}

/// 静默续期树根 session access，写回 human_session.access_token。
pub fn renew_session_access(home: &Path) -> Result<HumanSession, HumanSessionError> {
    let mut s = load_session(home)?;
    if s.role != SessionRole::Main {
        return Err(HumanSessionError::NotMain);
    }
    match crate::root_session::silent_renew(home, "agentx") {
        Ok(access) => {
            s.access_token = Some(access.access_token);
            if let Some(sid) = access.session_id {
                s.session_id = Some(sid);
            }
            s.updated_at = Utc::now();
            save_session(home, &s)?;
            Ok(s)
        }
        Err(e) => {
            // 尝试用 operator 重注册
            if let Some(op) = s.operator_session_token.clone() {
                let platform = std::env::var("AGENTX_DEVICE_PLATFORM").unwrap_or_else(|_| "linux".into());
                if let Some(tok) = crate::root_session::establish_root_session_after_login(
                    home,
                    Some(&op),
                    s.principal_id.as_deref(),
                    &platform,
                    "agentx",
                ) {
                    s.access_token = Some(tok);
                    s.updated_at = Utc::now();
                    save_session(home, &s)?;
                    return Ok(s);
                }
            }
            Err(HumanSessionError::Network(e.to_string()))
        }
    }
}

/// 刷新本机 office_unlocked 探测并写回。
pub fn refresh_office_unlock(home: &Path) -> Result<HumanSession, HumanSessionError> {
    let mut s = load_session(home)?;
    if s.role != SessionRole::Main {
        return Err(HumanSessionError::NotMain);
    }
    s.office_unlocked = probe_office_unlocked_in_home(Some(home));
    s.updated_at = Utc::now();
    save_session(home, &s)?;
    Ok(s)
}

/// 显式标记开权（付费回调落地文件或运维 `agentx office-unlock --set`）。
pub fn set_office_unlocked(
    home: &Path,
    unlocked: bool,
) -> Result<HumanSession, HumanSessionError> {
    let mut s = load_session(home)?;
    if s.role != SessionRole::Main {
        return Err(HumanSessionError::NotMain);
    }
    write_office_unlocked_flag(home, unlocked)?;
    s.office_unlocked = unlocked || probe_office_unlocked_in_home(Some(home));
    s.updated_at = Utc::now();
    save_session(home, &s)?;
    Ok(s)
}

/// 公开摘要（API/CLI whoami；不含 token 明文）。
#[derive(Debug, Serialize)]
pub struct SessionPublicView {
    pub role: SessionRole,
    pub principal_id: Option<String>,
    pub email: Option<String>,
    pub office_unlocked: bool,
    pub visibility: ProductVisibility,
    pub updated_at: DateTime<Utc>,
}

impl From<&HumanSession> for SessionPublicView {
    fn from(s: &HumanSession) -> Self {
        Self {
            role: s.role,
            principal_id: s.principal_id.clone(),
            email: s.email.clone(),
            office_unlocked: s.office_unlocked,
            visibility: s.visibility(),
            updated_at: s.updated_at,
        }
    }
}

/// 启动器/导航对「产品 id」的过滤：im / office 专用。
/// 其它系统能力（network 等）访客也放行——本函数只拦 im 与 office。
pub fn product_id_allowed(session: &HumanSession, product_id: &str) -> bool {
    let id = product_id.to_ascii_lowercase();
    let is_im = id == "im" || id.starts_with("im.") || id.contains("agentnet-im");
    let is_office = id == "office"
        || id.starts_with("office.")
        || id.starts_with("office-")
        || id.contains("office_suite")
        || id.contains("office-suite");
    let v = session.visibility();
    if is_im {
        return v.im_visible;
    }
    if is_office {
        return v.office_visible;
    }
    true
}

/// 能力是否可执行（可见 ≠ 可执行：Office 锁态可见但不可执行）。
pub fn product_id_usable(session: &HumanSession, product_id: &str) -> bool {
    let id = product_id.to_ascii_lowercase();
    let is_im = id == "im" || id.starts_with("im.") || id.contains("agentnet-im");
    let is_office = id == "office"
        || id.starts_with("office.")
        || id.starts_with("office-")
        || id.contains("office_suite")
        || id.contains("office-suite");
    let v = session.visibility();
    if is_im {
        return v.im_usable;
    }
    if is_office {
        return v.office_usable;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// 串行化改 env 的集成测，避免并行互踩 IM/entitlement URL。
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn tmp_home() -> PathBuf {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!("agentx-hsess-{n}"));
        let _ = fs::create_dir_all(&p);
        p
    }

    #[test]
    fn default_load_is_guest() {
        let home = tmp_home();
        let s = load_session(&home).unwrap();
        assert_eq!(s.role, SessionRole::Guest);
        let v = s.visibility();
        assert!(!v.im_visible && !v.office_visible);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn guest_visibility_hides_im_office_only() {
        let s = HumanSession::guest();
        let v = s.visibility();
        assert!(!v.im_usable && !v.office_usable);
        assert!(!v.im_visible && !v.office_visible);
    }

    #[test]
    fn main_visibility_office_locked_until_flag() {
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.principal_id = Some("human:test".into());
        s.office_unlocked = false;
        let v = s.visibility();
        assert!(v.im_visible && v.im_usable);
        assert!(v.office_visible && !v.office_usable);
        assert_eq!(
            v.office_lock_reason.as_deref(),
            Some("office_locked_purchase_required")
        );
        s.office_unlocked = true;
        let v2 = s.visibility();
        assert!(v2.office_usable && v2.office_lock_reason.is_none());
    }

    #[test]
    fn save_load_roundtrip() {
        let home = tmp_home();
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.principal_id = Some("human:abc".into());
        s.email = Some("a@b.c".into());
        s.refresh_token = Some("secret-refresh".into());
        save_session(&home, &s).unwrap();
        let loaded = load_session(&home).unwrap();
        assert_eq!(loaded.principal_id.as_deref(), Some("human:abc"));
        assert_eq!(loaded.refresh_token.as_deref(), Some("secret-refresh"));
        // 权限 0600
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(session_path(&home)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        switch_to_guest(&home).unwrap();
        assert_eq!(load_session(&home).unwrap().role, SessionRole::Guest);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn public_view_strips_tokens() {
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.access_token = Some("tok".into());
        let view = SessionPublicView::from(&s);
        let j = serde_json::to_string(&view).unwrap();
        assert!(!j.contains("tok"));
        assert!(j.contains("main"));
    }

    #[test]
    fn product_filter_guest_hides_im_office_keeps_network() {
        let s = HumanSession::guest();
        assert!(!product_id_allowed(&s, "im"));
        assert!(!product_id_allowed(&s, "office.approval"));
        assert!(product_id_allowed(&s, "network"));
        assert!(product_id_allowed(&s, "system.config"));
    }

    #[test]
    fn product_filter_main_office_visible_not_usable_when_locked() {
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.office_unlocked = false;
        assert!(product_id_allowed(&s, "office.hr"));
        assert!(!product_id_usable(&s, "office.hr"));
        assert!(product_id_usable(&s, "im"));
    }

    #[test]
    fn office_unlock_flag_roundtrip() {
        let home = tmp_home();
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.principal_id = Some("human:u".into());
        save_session(&home, &s).unwrap();
        set_office_unlocked(&home, true).unwrap();
        assert!(home.join("office/unlocked.flag").is_file());
        assert!(load_session(&home).unwrap().office_unlocked);
        set_office_unlocked(&home, false).unwrap();
        assert!(!home.join("office/unlocked.flag").is_file());
        let _ = fs::remove_dir_all(&home);
    }

    /// 付费权益 URL 探测：JSON office_unlocked=true → 写 flag 并返回 true。
    #[tokio::test]
    async fn entitlement_url_unlocks_and_persists_flag() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let _guard = ENV_LOCK.lock().unwrap();
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/entitlement/office"))
            .and(header("authorization", "Bearer tok-main"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "office_unlocked": true,
                "entitled": true
            })))
            .mount(&server)
            .await;

        let home = tmp_home();
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.principal_id = Some("human:pay".into());
        s.access_token = Some("tok-main".into());
        s.office_unlocked = false;
        save_session(&home, &s).unwrap();

        let url = format!("{}/entitlement/office", server.uri());
        std::env::set_var("AGENTX_OFFICE_ENTITLEMENT_URL", &url);
        // 清除 env unlock 干扰
        std::env::remove_var("AGENTX_OFFICE_UNLOCKED");

        let home2 = home.clone();
        let ok = tokio::task::spawn_blocking(move || probe_office_unlocked_in_home(Some(&home2)))
            .await
            .unwrap();
        assert!(ok, "entitlement should unlock office");
        assert!(
            home.join("office/unlocked.flag").is_file(),
            "flag should be written after paid entitlement"
        );
        std::env::remove_var("AGENTX_OFFICE_ENTITLEMENT_URL");
        let _ = fs::remove_dir_all(&home);
    }

    /// IM account-login 成功路径（wiremock 假 IM）。
    #[tokio::test]
    async fn main_login_via_mock_im_account_login() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let _guard = ENV_LOCK.lock().unwrap();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/im/auth/account-login"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "principal_id": "human:mock-user",
                "session_id": "sess-1",
                "refresh_token": "rt-1",
                "access_token": "at-1",
                "operator_session_token": "op-1"
            })))
            .mount(&server)
            .await;

        let home = tmp_home();
        std::env::set_var("AGENTX_IM_API_BASE", server.uri());
        // 避免树根 SESSION_DEVICE 外呼拖死（best-effort 失败仍应登录成功）
        std::env::remove_var("AGENTX_ROOT_SESSION_BASE");
        std::env::remove_var("AGENTX_OFFICE_UNLOCKED");

        let home2 = home.clone();
        let session = tokio::task::spawn_blocking(move || {
            login_main_with_im(&home2, "user@example.com", "secret-pass")
        })
        .await
        .unwrap()
        .expect("login should succeed against mock IM");

        assert_eq!(session.role, SessionRole::Main);
        assert_eq!(session.principal_id.as_deref(), Some("human:mock-user"));
        assert_eq!(session.email.as_deref(), Some("user@example.com"));
        assert!(session.visibility().im_usable);
        assert!(session.visibility().office_visible);
        assert!(!session.visibility().office_usable); // 未付费锁

        let loaded = load_session(&home).unwrap();
        assert_eq!(loaded.role, SessionRole::Main);

        std::env::remove_var("AGENTX_IM_API_BASE");
        let _ = fs::remove_dir_all(&home);
    }

    /// 错误密码 → IM HTTP 非 2xx。
    #[tokio::test]
    async fn main_login_rejects_bad_credentials() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let _guard = ENV_LOCK.lock().unwrap();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/im/auth/account-login"))
            .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
                "error": "invalid_credentials"
            })))
            .mount(&server)
            .await;

        let home = tmp_home();
        std::env::set_var("AGENTX_IM_API_BASE", server.uri());
        let home2 = home.clone();
        let err = tokio::task::spawn_blocking(move || {
            login_main_with_im(&home2, "bad@example.com", "wrong")
        })
        .await
        .unwrap()
        .unwrap_err();
        match err {
            HumanSessionError::ImHttp { status, .. } => assert_eq!(status, 401),
            other => panic!("expected ImHttp, got {other:?}"),
        }
        // 失败不得写成 Main
        assert_eq!(load_session(&home).unwrap().role, SessionRole::Guest);
        std::env::remove_var("AGENTX_IM_API_BASE");
        let _ = fs::remove_dir_all(&home);
    }

    /// 访客不得续期。
    #[test]
    fn renew_session_access_rejects_guest() {
        let home = tmp_home();
        save_session(&home, &HumanSession::guest()).unwrap();
        let err = renew_session_access(&home).unwrap_err();
        assert!(matches!(err, HumanSessionError::NotMain));
        let _ = fs::remove_dir_all(&home);
    }

    /// Main + 本机 device_credential → POST /api/v1/session → 写回 access_token（真 silent_renew 路径）。
    #[tokio::test]
    async fn renew_session_access_updates_token_via_root_session() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let _guard = ENV_LOCK.lock().unwrap();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/session"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "access-renewed-xyz",
                "token_type": "Bearer",
                "expires_in": 3600,
                "session_id": "sess-renew-1"
            })))
            .mount(&server)
            .await;

        let home = tmp_home();
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.principal_id = Some("human:renew".into());
        s.access_token = Some("access-old".into());
        save_session(&home, &s).unwrap();
        crate::root_session::save_device_pair(
            &home,
            &crate::root_session::DeviceCredentialPair {
                device_id: "dev-renew-1".into(),
                device_credential: "cred-renew-1".into(),
                owner_principal_id: Some("human:renew".into()),
            },
        )
        .unwrap();

        std::env::set_var("AGENTX_ROOT_IDENTITY_BASE", server.uri());
        let home2 = home.clone();
        let renewed = tokio::task::spawn_blocking(move || renew_session_access(&home2))
            .await
            .unwrap()
            .expect("renew_session_access should succeed against mock root");
        assert_eq!(renewed.access_token.as_deref(), Some("access-renewed-xyz"));
        assert_eq!(renewed.session_id.as_deref(), Some("sess-renew-1"));
        let loaded = load_session(&home).unwrap();
        assert_eq!(loaded.access_token.as_deref(), Some("access-renewed-xyz"));
        std::env::remove_var("AGENTX_ROOT_IDENTITY_BASE");
        let _ = fs::remove_dir_all(&home);
    }
}
