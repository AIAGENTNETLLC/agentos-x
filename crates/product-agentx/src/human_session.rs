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
/// 公网唯一后端出口 = `api.agentnet.ink`（`im.aiagentnet.cloud` DNS 已废，禁止再写）。
pub const DEFAULT_IM_API_BASE: &str = "https://api.agentnet.ink";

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
    /// 树根用户库 account_id（若 IM/身份响应提供；用于 commercial facts 查询）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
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
    /// 本机：Office 是否已开权（树根权益拉取成功 / 次要：license·flag）。
    #[serde(default)]
    pub office_unlocked: bool,
    /// L1 模块键（FIXPLAN PRO 套 L1）：`hr`/`project`/…；空 = 无 L1。
    /// 由 `refresh_office_unlock` 从 facts plan_id（pro/team）写入；**不**靠 sudo。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub office_l1: Vec<String>,
    /// PLAN 2026-08-08：组织付费席位包是否生效（挂 L1；默认 10 席）。
    #[serde(default)]
    pub org_seat_package_active: bool,
    /// 组织席位上限（付费包固定 10；可观测）。
    #[serde(default = "default_org_seat_cap")]
    pub org_seat_cap: u32,
    /// 已占用席位的 principal 列表（人 + agent）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub org_seat_occupancy: Vec<String>,
    /// 会话来源：None = 显式 `agentx login`；`Some("im-desktop")` = 从 Talk(IM 桌面)
    /// 登录态派生（E-13 单脑修复）。派生会话随 Talk 登出回落 Guest、随 credentials 刷新重派生；
    /// 显式 login 会话永不被 IM 侧状态降级。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derived_from: Option<String>,
}

fn default_org_seat_cap() -> u32 {
    10
}

impl HumanSession {
    pub fn guest() -> Self {
        Self {
            role: SessionRole::Guest,
            principal_id: None,
            account_id: None,
            email: None,
            session_id: None,
            refresh_token: None,
            operator_session_token: None,
            access_token: None,
            updated_at: Utc::now(),
            office_unlocked: false,
            office_l1: Vec::new(),
            org_seat_package_active: false,
            org_seat_cap: default_org_seat_cap(),
            org_seat_occupancy: Vec::new(),
            derived_from: None,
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
                // L0 全开（2026-08-04）：本机 Main 用户全部 L0 能力解锁，不做 L1 分档。
                // office_usable 永远 true、无锁态——所有 office 能力对 Main 可见即可用。
                // office_unlocked flag 仅作可观测性（SessionPublicView 透出、main_chain_status 记录），
                // 不再决定可用性。
                ProductVisibility {
                    role: SessionRole::Main,
                    im_visible: true,
                    im_usable: true,
                    office_visible: true,
                    office_usable: true,
                    office_lock_reason: None,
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

// ---- E-13 单脑：Talk(IM 桌面)登录态 → agentx 人会话派生 ----
//
// 脑裂根因：Talk 登录只写 `~/.config/agentnet/im-desktop/credentials.json`，而 agentx
// 各读取方只看 `$AGENTX_HOME/human_session.json`（缺→Guest）→ office.dispatch 把已登
// 主账号的用户当访客硬拒，还错文案让用户「再登主账号」。
//
// 修复 = 读取侧派生（单一写者仍是 IM 桌面，不引入跨进程写竞态）：
// 「这人是谁」的读取方统一走 `load_session_with_im_fallback`；`load_session` 保持纯文件
// 语义（突变/内部路径不受影响）。

/// IM 桌面（Talk）credentials 默认路径：`$HOME/.config/agentnet/im-desktop/credentials.json`。
/// 运维/调试可用 env `AGENTX_IM_CREDENTIALS_PATH` 覆盖。
///
/// 测试构建（cfg(test)）下不读 `$HOME` 默认路径——单测必须确定：真实 HOME 里若恰好有
/// Talk credentials（如在 agentx 用户环境跑测试），不得污染「默认即 Guest」的断言。
/// 测试请用 [`load_session_with_im_fallback_in`] 显式传路径。
pub fn im_credentials_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("AGENTX_IM_CREDENTIALS_PATH") {
        let p = PathBuf::from(p);
        if !p.as_os_str().is_empty() {
            return Some(p);
        }
    }
    #[cfg(not(test))]
    {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|h| h.join(".config/agentnet/im-desktop/credentials.json"))
    }
    #[cfg(test)]
    {
        None
    }
}

/// 派生标记值（`HumanSession::derived_from`）。
pub const DERIVED_FROM_IM_DESKTOP: &str = "im-desktop";

/// IM 桌面 StoredSession 只读镜像（字段与 monorepo `im-desktop-core/src/session.rs` 对齐；
/// 多余字段忽略；role 序列化为 snake_case "main"/"guest"）。
#[derive(Debug, Deserialize)]
struct ImCredentialsMirror {
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    principal_id: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    operator_session_token: Option<String>,
}

impl ImCredentialsMirror {
    fn non_empty(s: &Option<String>) -> bool {
        s.as_deref().map(str::trim).is_some_and(|t| !t.is_empty())
    }

    /// 可派生主账号 = role=main 且 principal_id 非空（票可缺：派生后仅身份生效，
    /// 外呼 401 由刷新路径处理；无票时 office 探测自然走离线次要源）。
    fn is_derivable_main(&self) -> bool {
        self.role.as_deref() == Some("main") && Self::non_empty(&self.principal_id)
    }
}

/// 读 IM credentials（不存在/解析失败 → None，按未登录处理）。
fn read_im_credentials(path: &Path) -> Option<ImCredentialsMirror> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn file_mtime(p: &Path) -> Option<std::time::SystemTime> {
    fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// 「这人是谁」统一读取入口（E-13）：先读 `human_session.json`，再按 IM(Talk) 登录态调和。
///
/// 规则：
/// 1. 文件 Main 且**非派生**（显式 `agentx login`）→ 原样返回，IM 侧状态永不降级它。
/// 2. 文件 Main 且派生自 Talk：
///    - Talk 仍是 main：credentials 比文件新 → 重派生（跟随 Talk 票刷新）；否则原样返回。
///    - Talk 已登出/非 main/缺文件 → 回落 Guest（登出同步）。
/// 3. 文件缺失或 Guest：Talk 有 main → 派生；否则原样（Guest）返回。
///
/// 派生 = 合成 Main 会话落盘（0600·`derived_from=im-desktop`）→ 复用
/// [`refresh_office_unlock`] 做开权探测（best-effort，树根不可达不破派生）。
/// `creds_override` 仅供测试显式传路径（避免改进程级 env 与并行测试互踩）；
/// 生产调用用 [`load_session_with_im_fallback`]。
pub fn load_session_with_im_fallback_in(
    home: &Path,
    creds_override: Option<&Path>,
) -> Result<HumanSession, HumanSessionError> {
    let file_sess = load_session(home)?;
    let derived = file_sess.derived_from.as_deref() == Some(DERIVED_FROM_IM_DESKTOP);

    // 规则 1：显式 login 的 Main 原样返回。
    if file_sess.role == SessionRole::Main && !derived {
        return Ok(file_sess);
    }

    let creds_path = creds_override
        .map(PathBuf::from)
        .or_else(im_credentials_path);
    let creds = creds_path.as_deref().and_then(read_im_credentials);
    let creds_main = creds.as_ref().is_some_and(ImCredentialsMirror::is_derivable_main);

    // 规则 2：派生的 Main。
    if file_sess.role == SessionRole::Main && derived {
        if creds_main {
            let newer = match (
                creds_path.as_deref().and_then(file_mtime),
                file_mtime(&session_path(home)),
            ) {
                (Some(c), Some(f)) => c > f,
                // mtime 不可得：信任已落盘的派生会话（票刷新由下次可比较时再跟）。
                _ => false,
            };
            if newer {
                return derive_session_from_im(home, creds.as_ref().expect("creds_main"));
            }
            return Ok(file_sess);
        }
        // Talk 已登出 → 同步回落 Guest。
        return switch_to_guest(home);
    }

    // 规则 3：文件缺失/Guest → 尝试派生。
    if creds_main {
        return derive_session_from_im(home, creds.as_ref().expect("creds_main"));
    }
    Ok(file_sess)
}

/// 生产入口：见 [`load_session_with_im_fallback_in`]。
pub fn load_session_with_im_fallback(home: &Path) -> Result<HumanSession, HumanSessionError> {
    load_session_with_im_fallback_in(home, None)
}

/// 从 Talk credentials 合成 Main 会话并落盘（0600），随后 best-effort 开权探测。
fn derive_session_from_im(
    home: &Path,
    creds: &ImCredentialsMirror,
) -> Result<HumanSession, HumanSessionError> {
    let operator = creds
        .operator_session_token
        .clone()
        .filter(|s| !s.trim().is_empty());
    let account_id = operator
        .as_deref()
        .and_then(account_id_from_operator_jwt);
    let access_token = creds
        .access_token
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| operator.clone());
    let session = HumanSession {
        role: SessionRole::Main,
        principal_id: creds.principal_id.clone(),
        account_id,
        email: creds.email.clone(),
        session_id: creds.session_id.clone(),
        refresh_token: creds.refresh_token.clone(),
        operator_session_token: operator,
        access_token,
        updated_at: Utc::now(),
        office_unlocked: false,
        office_l1: Vec::new(),
        org_seat_package_active: false,
        org_seat_cap: default_org_seat_cap(),
        org_seat_occupancy: Vec::new(),
        derived_from: Some(DERIVED_FROM_IM_DESKTOP.to_string()),
    };
    save_session(home, &session)?;
    // 开权探测（与 login_main_with_im 同尾段；内部走纯 load_session，无递归）。
    let session = refresh_office_unlock(home).unwrap_or(session);
    Ok(session)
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
    pub account_id: Option<String>,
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

/// 默认树根基址（Office `root-commercial/facts`；与 api 出口同 host）。
pub const DEFAULT_TREE_ROOT_BASE: &str = "https://api.agentnet.ink";

/// 树根基址（Office 权益查询）。
/// 顺序：`AGENTX_TREE_ROOT_BASE` → `AGENTX_ROOT_IDENTITY_BASE` → 出厂默认 `DEFAULT_TREE_ROOT_BASE`。
/// **不读** `ROOT_IDENTITY_URL`（那是 AGIN 身份服务，路径常带 `/identity` 前缀，不能当 facts 基址混用）。
pub fn tree_root_base() -> Option<String> {
    std::env::var("AGENTX_TREE_ROOT_BASE")
        .or_else(|_| std::env::var("AGENTX_ROOT_IDENTITY_BASE"))
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| Some(DEFAULT_TREE_ROOT_BASE.trim_end_matches('/').to_string()))
}

fn entitlement_bearer(session: &HumanSession) -> Option<String> {
    // GAP-2（2026-08-04）：人 operator JWT 优先，服务票（AGENTX_ROOT_FACTS_TOKEN）仅运维兜底。
    // 设计铁律 §0.1：本机只用**人 operator JWT** 查 facts；禁止烤入/持有服务票。
    // 旧实现把服务票 env 放最高优先级——客户盘若误留 env，人 JWT 自查路径被旁路。
    // 现反序：人 JWT → access_token → 服务票（运维兜底·不烤 ISO）。
    session
        .operator_session_token
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| session.access_token.clone())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::var("AGENTX_ROOT_FACTS_TOKEN")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
}

/// 从树根商业事实 JSON 判定是否已购 Office/AgentOS X 类权益。
///
/// 支持：
/// - `entitlementStatus` / `entitlement_status` = `paid_active`
/// - `office_unlocked` / `entitled` = true
/// - `entitlements[]` 中 product/product_line 命中 + status active/paid_active + plan 非 personal_free
pub fn office_entitled_from_json(v: &serde_json::Value) -> bool {
    if v.get("office_unlocked").and_then(|x| x.as_bool()) == Some(true)
        || v.get("entitled").and_then(|x| x.as_bool()) == Some(true)
    {
        return true;
    }
    let status = v
        .get("entitlementStatus")
        .or_else(|| v.get("entitlement_status"))
        .and_then(|x| x.as_str())
        .unwrap_or("");
    if status.eq_ignore_ascii_case("paid_active") {
        return true;
    }
    let plan = v
        .get("planId")
        .or_else(|| v.get("plan_id"))
        .and_then(|x| x.as_str())
        .unwrap_or("");
    if !plan.is_empty()
        && plan != "personal_free"
        && (status.eq_ignore_ascii_case("active") || status.eq_ignore_ascii_case("paid_active"))
    {
        return true;
    }
    if let Some(arr) = v.get("entitlements").and_then(|x| x.as_array()) {
        for e in arr {
            let product = e
                .get("product")
                .or_else(|| e.get("product_line"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let st = e
                .get("status")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let plan_id = e
                .get("plan_id")
                .or_else(|| e.get("planId"))
                .and_then(|x| x.as_str())
                .unwrap_or("");
            // GAP-3（2026-08-04）：移除 `|| product == "website"`。
            // 设计铁律 §0.3：`website`/`im`/`agentx`/`agentnet_team` 行**不单独**开 Office。
            // 旧实现把 website 计入 product_hit → website+team plan 会误开 Office（违反 §0.3）。
            let product_hit = product.contains("agentos")
                || product == "office"
                || product.contains("office");
            let status_hit = st == "active" || st == "paid_active";
            let plan_hit = plan_id != "personal_free" && !plan_id.is_empty();
            if product_hit && status_hit && (plan_hit || st == "paid_active") {
                return true;
            }
            // agentos_x product with active status even if plan free-tier name missing
            if (product == "agentos_x" || product.contains("agentos_x")) && status_hit {
                return true;
            }
        }
    }
    false
}

/// 从 operator JWT 载荷解析树根 `account_id`（不验签，只读 claims）。
/// 约定：`sub` = `human:{account_id}` 或 `account_id` 字段。
pub fn account_id_from_operator_jwt(token: &str) -> Option<String> {
    let mut parts = token.split('.');
    let _hdr = parts.next()?;
    let payload_b64 = parts.next()?;
    let payload = base64url_decode(payload_b64)?;
    let v: serde_json::Value = serde_json::from_slice(&payload).ok()?;
    if let Some(aid) = v
        .get("account_id")
        .or_else(|| v.get("accountId"))
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(aid.to_string());
    }
    let sub = v.get("sub").and_then(|x| x.as_str()).map(str::trim)?;
    if let Some(rest) = sub.strip_prefix("human:") {
        let rest = rest.trim();
        if !rest.is_empty() {
            return Some(rest.to_string());
        }
    }
    if !sub.is_empty() && !sub.contains(':') {
        return Some(sub.to_string());
    }
    None
}

fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    URL_SAFE_NO_PAD.decode(input).ok().or_else(|| {
        let mut s = input.replace('-', "+").replace('_', "/");
        while s.len() % 4 != 0 {
            s.push('=');
        }
        base64::engine::general_purpose::STANDARD.decode(s).ok()
    })
}

/// 解析会话上的树根 account_id（字段或 operator JWT）。
pub fn resolve_account_id(session: &HumanSession) -> Option<String> {
    if let Some(a) = session
        .account_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(a.to_string());
    }
    session
        .operator_session_token
        .as_deref()
        .filter(|s| !s.is_empty())
        .and_then(account_id_from_operator_jwt)
}

/// L1 六模块键（PRO/Team 全开 · FIXPLAN 2026-08-07）。
pub const OFFICE_L1_ALL_KEYS: &[&str] = &[
    "hr",
    "project",
    "asset",
    "recruiting",
    "customerservice",
    "governance",
];

/// plan_id 是否授予 L1（主认官网 `pro`/`team`；兼容旧 `agentos_pro_*`/`agentos_team_*`）。
/// starter / personal_free **永不** L1。
pub fn plan_id_grants_office_l1(plan_id: &str) -> bool {
    let p = plan_id.trim().to_ascii_lowercase();
    if p.is_empty() || p == "personal_free" {
        return false;
    }
    if p.contains("starter") || p == "starter" {
        return false;
    }
    matches!(p.as_str(), "pro" | "team")
        || p.starts_with("agentos_pro")
        || p.starts_with("agentos_team")
}

/// 从树根 facts JSON 解析 L1 键列表（纯函数 · 可单测）。
pub fn office_l1_keys_from_facts_json(v: &serde_json::Value) -> Vec<String> {
    let mut plans: Vec<String> = Vec::new();
    // account.plan_id
    if let Some(p) = v
        .get("account")
        .and_then(|a| a.get("plan_id").or_else(|| a.get("planId")))
        .and_then(|x| x.as_str())
    {
        plans.push(p.to_string());
    }
    if let Some(p) = v
        .get("planId")
        .or_else(|| v.get("plan_id"))
        .and_then(|x| x.as_str())
    {
        plans.push(p.to_string());
    }
    if let Some(arr) = v.get("entitlements").and_then(|x| x.as_array()) {
        for e in arr {
            let st = e
                .get("status")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let status_ok = st == "active" || st == "paid_active" || st.is_empty();
            if !status_ok {
                continue;
            }
            if let Some(p) = e
                .get("plan_id")
                .or_else(|| e.get("planId"))
                .and_then(|x| x.as_str())
            {
                plans.push(p.to_string());
            }
        }
    }
    // top-level entitlementStatus paid + plan
    let top_status = v
        .get("entitlementStatus")
        .or_else(|| v.get("entitlement_status"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if top_status == "paid_active" || top_status == "active" {
        if let Some(p) = v
            .get("planId")
            .or_else(|| v.get("plan_id"))
            .and_then(|x| x.as_str())
        {
            plans.push(p.to_string());
        }
    }

    if plans.iter().any(|p| plan_id_grants_office_l1(p)) {
        return OFFICE_L1_ALL_KEYS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
    }
    Vec::new()
}

/// 向树根查询 Office facts JSON（L0+L1 共用）。
pub fn query_tree_root_office_facts(session: &HumanSession) -> Option<serde_json::Value> {
    if session.role != SessionRole::Main {
        return None;
    }
    let bearer = entitlement_bearer(session)?;
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .ok()?;

    let account_id = resolve_account_id(session);

    // ① 契约主路径（必须 account_id）
    if let (Some(base), Some(acct)) = (tree_root_base(), account_id.as_deref()) {
        let url = format!(
            "{base}/api/v1/root-commercial/facts?account_id={}",
            urlencoding_loose(acct)
        );
        if let Ok(resp) = client.get(&url).bearer_auth(&bearer).send() {
            if resp.status().is_success() {
                if let Ok(v) = resp.json::<serde_json::Value>() {
                    return Some(v);
                }
            }
        }
    }

    // ② 可选完整 URL（测试/过渡）
    if let Ok(full) = std::env::var("AGENTX_OFFICE_ENTITLEMENT_URL") {
        let full = full.trim();
        if !full.is_empty() {
            if let Ok(resp) = client.get(full).bearer_auth(&bearer).send() {
                if resp.status().is_success() {
                    if let Ok(v) = resp.json::<serde_json::Value>() {
                        return Some(v);
                    }
                }
            }
        }
    }
    None
}

/// 向树根查询 Office 权益。**主路径 = ROOT_ENTITLEMENT**  
/// `GET {base}/api/v1/root-commercial/facts?account_id=`  
/// Bearer 优先人 JWT。  
/// 可选：`AGENTX_OFFICE_ENTITLEMENT_URL` 完整 URL（非契约）。
pub fn query_tree_root_office_entitlement(session: &HumanSession) -> Option<bool> {
    query_tree_root_office_facts(session).map(|v| office_entitled_from_json(&v))
}

fn urlencoding_loose(s: &str) -> String {
    // 最小编码：email @ 等
    s.chars()
        .map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => c.to_string(),
            _ => format!("%{:02X}", c as u8),
        })
        .collect()
}

/// 探测本机 Office 是否已开权。
///
/// 顺序（主语义 = 树根权益）：
/// 1. env `AGENTX_OFFICE_UNLOCKED`
/// 2. **树根 entitlement 查询**（Main 会话 + 配置了树根基址/URL）
/// 3. 次要：`/etc/agentx/office/license.dat`（离线交付）
/// 4. 次要：`$AGENTX_HOME/office/unlocked.flag`
///
/// **不把「贴硬件锚」当主路径**（见 delivery 工程对齐文档）。
pub fn probe_office_unlocked() -> bool {
    probe_office_unlocked_in_home(None)
}

/// 同 [`probe_office_unlocked`]，可指定 home。
pub fn probe_office_unlocked_in_home(home: Option<&Path>) -> bool {
    if std::env::var("AGENTX_OFFICE_UNLOCKED")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        return true;
    }
    // 主路径：树根权益（需 Main 会话）
    if let Some(h) = home {
        if let Ok(sess) = load_session(h) {
            if sess.role == SessionRole::Main {
                if let Some(entitled) = query_tree_root_office_entitlement(&sess) {
                    if entitled {
                        let _ = write_office_unlocked_flag(h, true);
                        return true;
                    }
                    // 明确未购：不因旧 flag 误开？仍允许本地 license/flag 作为次要离线手段
                }
            }
        }
    }
    // 次要：离线 license 文件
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
    let mut account_id = parsed
        .account_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    if account_id.is_none() {
        if let Some(ref op) = operator {
            account_id = account_id_from_operator_jwt(op);
        }
    }
    let session = HumanSession {
        role: SessionRole::Main,
        principal_id: Some(parsed.principal_id),
        account_id,
        email: Some(email.to_string()),
        session_id: parsed.session_id,
        refresh_token: parsed.refresh_token,
        operator_session_token: operator,
        access_token: access,
        updated_at: Utc::now(),
        office_unlocked: false,
        office_l1: Vec::new(),
        org_seat_package_active: false,
        org_seat_cap: default_org_seat_cap(),
        org_seat_occupancy: Vec::new(),
        derived_from: None,
    };
    save_session(home, &session)?;
    // 登录后：resolve account_id + GET root-commercial/facts
    let session = refresh_office_unlock(home).unwrap_or(session);
    Ok(session)
}

/// 静默续期树根 session access，写回 human_session.access_token。
pub fn renew_session_access(home: &Path) -> Result<HumanSession, HumanSessionError> {
    // E-13：统一走 IM 派生加载（Talk 已登即 Main），续期对象与「这人是谁」单脑一致。
    let mut s = load_session_with_im_fallback(home)?;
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

/// 刷新本机 office_unlocked + office_l1：优先树根 commercial facts，再叠加本地次要信号。
pub fn refresh_office_unlock(home: &Path) -> Result<HumanSession, HumanSessionError> {
    let mut s = load_session(home)?;
    if s.role != SessionRole::Main {
        return Err(HumanSessionError::NotMain);
    }
    if s.account_id.as_deref().unwrap_or("").is_empty() {
        if let Some(aid) = resolve_account_id(&s) {
            s.account_id = Some(aid);
        }
    }
    // 一次 facts 同时解析 L0 + L1 + seats（FIXPLAN B3 / PLAN 2026-08-08）
    let facts_opt = query_tree_root_office_facts(&s);
    if let Some(ref facts) = facts_opt {
        if office_entitled_from_json(facts) {
            let _ = write_office_unlocked_flag(home, true);
            s.office_unlocked = true;
        } else {
            s.office_unlocked = probe_office_unlocked_in_home(Some(home));
        }
        s.office_l1 = office_l1_keys_from_facts_json(facts);
        apply_org_seat_fields_from_facts_and_env(&mut s, Some(facts));
    } else {
        s.office_unlocked = probe_office_unlocked_in_home(Some(home));
        // facts 不可达：保留既有 office_l1 / seats（不因网络抖动清空）
        apply_org_seat_fields_from_facts_and_env(&mut s, None);
    }
    // 开发旁路 env OFFICE_L1（与 office-suite-api 一致）
    if s.office_l1.is_empty() {
        if let Ok(list) = std::env::var("OFFICE_L1") {
            let keys: Vec<String> = list
                .split(',')
                .map(|x| x.trim().to_ascii_lowercase())
                .filter(|x| !x.is_empty())
                .collect();
            if keys.iter().any(|k| k == "*") {
                s.office_l1 = OFFICE_L1_ALL_KEYS.iter().map(|k| (*k).to_string()).collect();
            } else if !keys.is_empty() {
                s.office_l1 = keys;
            }
        }
    }
    // PLAN 2026-08-08：席位包 + 占用（L1 门读 human_session JSON）
    apply_org_seat_fields_from_facts_and_env(&mut s, None);
    // Ensure current main principal occupies a seat when package active
    ensure_principal_in_seat_occupancy(&mut s);
    s.updated_at = Utc::now();
    save_session(home, &s)?;
    Ok(s)
}

/// Map facts/env → org seat package fields on session.
pub fn apply_org_seat_fields_from_facts_and_env(
    s: &mut HumanSession,
    facts: Option<&serde_json::Value>,
) {
    s.org_seat_cap = default_org_seat_cap();
    if let Ok(cap) = std::env::var("OFFICE_ORG_SEAT_CAP") {
        if let Ok(n) = cap.parse::<u32>() {
            if n > 0 {
                s.org_seat_cap = n;
            }
        }
    }
    // Package active: env override, or any paid L1, or facts seat package flag
    if std::env::var("OFFICE_ORG_SEAT_PACKAGE").ok().as_deref() == Some("1") {
        s.org_seat_package_active = true;
    }
    if let Some(v) = facts {
        if v.get("org_seat_package_active")
            .and_then(|x| x.as_bool())
            .unwrap_or(false)
        {
            s.org_seat_package_active = true;
        }
        if let Some(cap) = v.get("org_seat_cap").and_then(|x| x.as_u64()) {
            if cap > 0 {
                s.org_seat_cap = cap as u32;
                s.org_seat_package_active = true;
            }
        }
        if let Some(arr) = v.get("org_seat_occupancy").and_then(|x| x.as_array()) {
            s.org_seat_occupancy = arr
                .iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect();
        }
    }
    // Having L1 keys implies paid org package for this product (10-seat SKU)
    if !s.office_l1.is_empty() {
        s.org_seat_package_active = true;
    }
    if let Ok(list) = std::env::var("OFFICE_SEAT_OCCUPANCY") {
        for p in list.split(',') {
            let t = p.trim();
            if !t.is_empty() && !s.org_seat_occupancy.iter().any(|e| e == t) {
                s.org_seat_occupancy.push(t.to_string());
            }
        }
    }
}

fn ensure_principal_in_seat_occupancy(s: &mut HumanSession) {
    if !s.org_seat_package_active {
        return;
    }
    let pid = s
        .principal_id
        .clone()
        .or_else(|| s.account_id.clone())
        .or_else(|| s.email.clone());
    if let Some(p) = pid {
        if !p.is_empty() && !s.org_seat_occupancy.iter().any(|e| e == &p) {
            // Only auto-add if under cap
            if (s.org_seat_occupancy.len() as u32) < s.org_seat_cap {
                s.org_seat_occupancy.push(p);
            }
        }
    }
}

/// 显式标记开权（付费回调落地文件或运维 `agentx office-unlock --set`）。
pub fn set_office_unlocked(
    home: &Path,
    unlocked: bool,
) -> Result<HumanSession, HumanSessionError> {
    // E-13：统一走 IM 派生加载（Talk 已登即 Main）。
    let mut s = load_session_with_im_fallback(home)?;
    if s.role != SessionRole::Main {
        return Err(HumanSessionError::NotMain);
    }
    write_office_unlocked_flag(home, unlocked)?;
    s.office_unlocked = unlocked || probe_office_unlocked_in_home(Some(home));
    // 不在此清空 L1：L1 由 refresh/facts 管理；仅关 L0 flag 时仍可 refresh 再写
    s.updated_at = Utc::now();
    save_session(home, &s)?;
    Ok(s)
}

/// 公开摘要（API/CLI whoami；不含 token 明文）。
#[derive(Debug, Clone, Serialize)]
pub struct SessionPublicView {
    pub role: SessionRole,
    pub principal_id: Option<String>,
    pub email: Option<String>,
    pub office_unlocked: bool,
    /// L1 模块键（无 token）；空 = 无 L1。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub office_l1: Vec<String>,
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
            office_l1: s.office_l1.clone(),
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
///
/// **L0 全开（2026-08-04）**：所有 office 能力对 Main 用户**全部可用**——
/// 不做 L1 分档，无 free_tier/paid 区分。Main → `office_usable` 永远 true
///（[`HumanSession::visibility`] 已改）；访客由 [`product_id_allowed`] 拦截。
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
        // L0 全开：所有 office 能力对 Main 可用（office_usable 永远 true）。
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
        // 并行测试防撞：macOS 时钟粒度 ~1µs，同进程并发用例可能拿到同一 as_nanos，
        // 导致 A 用例 remove_dir_all 拆掉 B 用例的家目录（NotFound  flake）。加进程内序号兜底。
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "agentx-hsess-{n}-{}",
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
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
    fn main_visibility_office_always_usable_l0_full_unlock() {
        // L0 全开（2026-08-04）：Main 用户 office_usable 永远 true、无锁态，
        // 与 office_unlocked flag 无关（flag 仅作可观测性）。
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.principal_id = Some("human:test".into());
        s.office_unlocked = false;
        let v = s.visibility();
        assert!(v.im_visible && v.im_usable);
        assert!(v.office_visible && v.office_usable, "L0 全开：office_unlocked=false 也可用");
        assert!(v.office_lock_reason.is_none(), "L0 全开：无锁态原因");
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

    // ---- E-13 单脑：Talk(IM 桌面)登录态派生 ----

    /// 写一份 IM 桌面 credentials 镜像（字段对齐 im-desktop-core StoredSession）。
    fn write_im_creds(dir: &Path, role: &str, principal_id: &str, email: &str) -> PathBuf {
        let p = dir.join(format!("im-creds-{role}-{}.json", principal_id.replace(':', "_")));
        let body = serde_json::json!({
            "role": role,
            "principal_id": principal_id,
            "email": email,
            "access_token": "",
            "refresh_token": "",
            "session_id": "im-sess-1",
            "operator_session_token": "",
            "operator_expires_at": null,
        });
        fs::write(&p, serde_json::to_string_pretty(&body).unwrap()).unwrap();
        p
    }

    #[test]
    fn im_fallback_derives_main_when_session_missing() {
        let home = tmp_home();
        let creds = write_im_creds(&home, "main", "human:talk-1", "talk@example.com");
        // 无 human_session.json + Talk main credentials → 派生 Main 并落盘。
        // （无 operator/access 票 → 权益探测离线走次要源 → office_unlocked flag=false）
        // L0 全开（2026-08-04）：flag=false 不影响可用性——Main 永远 office_usable=true。
        let s = load_session_with_im_fallback_in(&home, Some(&creds)).unwrap();
        assert_eq!(s.role, SessionRole::Main);
        assert_eq!(s.principal_id.as_deref(), Some("human:talk-1"));
        assert_eq!(s.email.as_deref(), Some("talk@example.com"));
        assert_eq!(s.derived_from.as_deref(), Some(DERIVED_FROM_IM_DESKTOP));
        assert!(!s.office_unlocked);
        let on_disk = load_session(&home).unwrap();
        assert_eq!(on_disk.role, SessionRole::Main);
        assert_eq!(
            on_disk.derived_from.as_deref(),
            Some(DERIVED_FROM_IM_DESKTOP)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(session_path(&home)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn im_fallback_guest_when_creds_missing_or_guest() {
        let home = tmp_home();
        // credentials 文件不存在 → Guest，且不落盘。
        let missing = home.join("no-such-creds.json");
        let s = load_session_with_im_fallback_in(&home, Some(&missing)).unwrap();
        assert_eq!(s.role, SessionRole::Guest);
        assert!(!session_path(&home).exists());
        // credentials 是 guest（Talk 未登录态）→ 不派生。
        let guest_creds = write_im_creds(&home, "guest", "", "");
        let s2 = load_session_with_im_fallback_in(&home, Some(&guest_creds)).unwrap();
        assert_eq!(s2.role, SessionRole::Guest);
        assert!(!session_path(&home).exists());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn im_fallback_keeps_explicit_login_main() {
        let home = tmp_home();
        // 显式 `agentx login` 的 Main（无派生标记）。
        let mut explicit = HumanSession::guest();
        explicit.role = SessionRole::Main;
        explicit.principal_id = Some("human:explicit".into());
        save_session(&home, &explicit).unwrap();
        // Talk 是另一个账号 → 显式 login 不被覆盖。
        let creds = write_im_creds(&home, "main", "human:talk-other", "other@e.c");
        let s = load_session_with_im_fallback_in(&home, Some(&creds)).unwrap();
        assert_eq!(s.principal_id.as_deref(), Some("human:explicit"));
        assert!(s.derived_from.is_none());
        // Talk 登出 → 显式会话也不被降级。
        let guest_creds = write_im_creds(&home, "guest", "", "");
        let s2 = load_session_with_im_fallback_in(&home, Some(&guest_creds)).unwrap();
        assert_eq!(s2.role, SessionRole::Main);
        assert_eq!(s2.principal_id.as_deref(), Some("human:explicit"));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn im_fallback_reverts_guest_when_talk_logged_out() {
        let home = tmp_home();
        let creds = write_im_creds(&home, "main", "human:talk-1", "t@e.c");
        let s = load_session_with_im_fallback_in(&home, Some(&creds)).unwrap();
        assert_eq!(s.role, SessionRole::Main);
        // Talk 登出（IM 桌面 clear 语义 = 覆写 guest credentials）→ 派生会话同步回落。
        let guest_creds = write_im_creds(&home, "guest", "", "");
        let s2 = load_session_with_im_fallback_in(&home, Some(&guest_creds)).unwrap();
        assert_eq!(s2.role, SessionRole::Guest);
        assert_eq!(load_session(&home).unwrap().role, SessionRole::Guest);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn im_fallback_rederives_when_creds_newer() {
        let home = tmp_home();
        let creds = write_im_creds(&home, "main", "human:talk-1", "old@e.c");
        let s = load_session_with_im_fallback_in(&home, Some(&creds)).unwrap();
        assert_eq!(s.email.as_deref(), Some("old@e.c"));
        // Talk 侧刷新票/资料（重写 credentials → mtime 变新）→ 重派生跟随。
        std::thread::sleep(std::time::Duration::from_millis(20));
        let creds2 = write_im_creds(&home, "main", "human:talk-1", "new@e.c");
        let s2 = load_session_with_im_fallback_in(&home, Some(&creds2)).unwrap();
        assert_eq!(s2.email.as_deref(), Some("new@e.c"));
        assert_eq!(
            s2.derived_from.as_deref(),
            Some(DERIVED_FROM_IM_DESKTOP)
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn im_fallback_ignores_malformed_credentials() {
        let home = tmp_home();
        let bad = home.join("broken-creds.json");
        fs::write(&bad, "{not json").unwrap();
        let s = load_session_with_im_fallback_in(&home, Some(&bad)).unwrap();
        assert_eq!(s.role, SessionRole::Guest);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn im_fallback_default_guest_unaffected_without_override() {
        // 生产 wrapper：无 credentials（测试构建不读真实 HOME）→ 纯文件语义。
        let home = tmp_home();
        let s = load_session_with_im_fallback(&home).unwrap();
        assert_eq!(s.role, SessionRole::Guest);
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
    fn product_filter_main_office_usable_l0_full_unlock() {
        // L0 全开（2026-08-04）：office_unlocked=false 时 office.hr 也可用。
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.office_unlocked = false;
        assert!(product_id_allowed(&s, "office.hr"));
        assert!(product_id_usable(&s, "office.hr"), "L0 全开：office_unlocked=false 也可用");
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

    #[test]
    fn office_entitled_from_json_paid_status_and_agentos_product() {
        assert!(office_entitled_from_json(&serde_json::json!({
            "entitlementStatus": "paid_active",
            "planId": "smb_business"
        })));
        assert!(office_entitled_from_json(&serde_json::json!({
            "entitlements": [{
                "product": "agentos_x",
                "status": "active",
                "plan_id": "agentos_pro_monthly"
            }]
        })));
        assert!(!office_entitled_from_json(&serde_json::json!({
            "entitlementStatus": "free_active",
            "planId": "personal_free"
        })));
        assert!(!office_entitled_from_json(&serde_json::json!({
            "entitlements": [{
                "product": "website",
                "status": "active",
                "plan_id": "personal_free"
            }]
        })));
        // GAP-3 回归（2026-08-04）：website + team plan 也不开 Office。
        // 设计铁律 §0.3：website/im/agentx/agentnet_team 行不单独开 Office。
        // 旧实现因 `|| product == "website"` 会误开，此处锁定修复。
        assert!(!office_entitled_from_json(&serde_json::json!({
            "entitlements": [{
                "product": "website",
                "status": "active",
                "plan_id": "team_monthly"
            }]
        })));
        // 同理：im / agentx / agentnet_team 产品行也不单独开 Office
        assert!(!office_entitled_from_json(&serde_json::json!({
            "entitlements": [{
                "product": "im",
                "status": "paid_active",
                "plan_id": "pro_monthly"
            }]
        })));
        assert!(!office_entitled_from_json(&serde_json::json!({
            "entitlements": [{
                "product": "agentx",
                "status": "paid_active",
                "plan_id": "pro_monthly"
            }]
        })));
        // 正向对照：agentos_x 产品行 → 开权
        assert!(office_entitled_from_json(&serde_json::json!({
            "entitlements": [{
                "product": "agentos_x",
                "status": "paid_active",
                "plan_id": "agentos_pro_monthly"
            }]
        })));
    }

    #[test]
    fn plan_id_grants_office_l1_pro_team_not_starter() {
        assert!(plan_id_grants_office_l1("pro"));
        assert!(plan_id_grants_office_l1("team"));
        assert!(plan_id_grants_office_l1("agentos_pro_monthly"));
        assert!(plan_id_grants_office_l1("agentos_team_annual"));
        assert!(!plan_id_grants_office_l1("personal_free"));
        assert!(!plan_id_grants_office_l1("starter"));
        assert!(!plan_id_grants_office_l1("agentos_starter_monthly"));
    }

    #[test]
    fn office_l1_keys_from_facts_pro_and_starter() {
        let six = office_l1_keys_from_facts_json(&serde_json::json!({
            "entitlements": [{
                "product_line": "agentos_x",
                "status": "paid_active",
                "plan_id": "pro"
            }]
        }));
        assert_eq!(six.len(), 6);
        assert!(six.contains(&"hr".to_string()));
        assert!(six.contains(&"governance".to_string()));

        let team = office_l1_keys_from_facts_json(&serde_json::json!({
            "account": { "plan_id": "team", "status": "active" },
            "entitlements": [{
                "product_line": "website",
                "status": "active",
                "plan_id": "team"
            }]
        }));
        assert_eq!(team.len(), 6);

        let free = office_l1_keys_from_facts_json(&serde_json::json!({
            "entitlements": [{
                "product": "agentos_x",
                "status": "active",
                "plan_id": "personal_free"
            }]
        }));
        assert!(free.is_empty());

        let starter = office_l1_keys_from_facts_json(&serde_json::json!({
            "entitlements": [{
                "product_line": "agentos_x",
                "status": "paid_active",
                "plan_id": "agentos_starter_monthly"
            }]
        }));
        assert!(starter.is_empty(), "历史 starter 永不给 L1");
    }

    #[test]
    fn org_seat_fields_survive_session_save_load() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.principal_id = Some("human:seat".into());
        s.office_l1 = vec!["hr".into()];
        s.org_seat_package_active = true;
        s.org_seat_cap = 10;
        s.org_seat_occupancy = vec!["human:seat".into(), "agent:1".into()];
        save_session(home, &s).unwrap();
        let loaded = load_session(home).unwrap();
        assert!(loaded.org_seat_package_active);
        assert_eq!(loaded.org_seat_cap, 10);
        assert_eq!(loaded.org_seat_occupancy.len(), 2);
        assert!(loaded.org_seat_occupancy.contains(&"agent:1".to_string()));
    }

    #[test]
    fn apply_org_seat_activates_package_when_l1_present() {
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.principal_id = Some("p1".into());
        s.office_l1 = vec!["hr".into()];
        apply_org_seat_fields_from_facts_and_env(&mut s, None);
        ensure_principal_in_seat_occupancy(&mut s);
        assert!(s.org_seat_package_active);
        assert!(s.org_seat_occupancy.contains(&"p1".to_string()));
    }

    #[test]
    fn office_l1_survives_session_save_load() {
        let home = tmp_home();
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.principal_id = Some("human:u".into());
        s.office_unlocked = true;
        s.office_l1 = OFFICE_L1_ALL_KEYS.iter().map(|k| (*k).to_string()).collect();
        save_session(&home, &s).unwrap();
        let loaded = load_session(&home).unwrap();
        assert_eq!(loaded.office_l1.len(), 6);
        assert!(loaded.office_l1.contains(&"asset".to_string()));
        let _ = fs::remove_dir_all(&home);
    }

    /// GAP-2 回归（2026-08-04）：人 operator JWT 优先于服务票。
    /// 设计铁律 §0.1：本机只用人 JWT 查 facts；服务票仅运维兜底。
    #[test]
    fn entitlement_bearer_prefers_human_jwt_over_service_token() {
        let _g = env_lock();
        std::env::set_var("AGENTX_ROOT_FACTS_TOKEN", "service-ticket-tok");

        // 有人 JWT → 必须返回人 JWT（即使服务票 env 已设）
        let mut s = HumanSession::guest();
        s.operator_session_token = Some("human-op-jwt".into());
        assert_eq!(
            entitlement_bearer(&s).as_deref(),
            Some("human-op-jwt"),
            "人 operator JWT 必须优先于服务票 env"
        );

        // 无 operator_session_token 但有 access_token → 用 access_token
        s.operator_session_token = None;
        s.access_token = Some("human-access-tok".into());
        assert_eq!(
            entitlement_bearer(&s).as_deref(),
            Some("human-access-tok"),
            "access_token 应优先于服务票 env"
        );

        // 两者都无 → 才回落服务票 env
        s.operator_session_token = None;
        s.access_token = None;
        assert_eq!(
            entitlement_bearer(&s).as_deref(),
            Some("service-ticket-tok"),
            "无人 JWT 时才回落服务票 env（运维兜底）"
        );

        // 全无 → None
        std::env::remove_var("AGENTX_ROOT_FACTS_TOKEN");
        assert!(entitlement_bearer(&s).is_none(), "全无 bearer 时返回 None");
    }

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    #[test]
    fn account_id_from_operator_jwt_sub_human_prefix() {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
        let payload =
            URL_SAFE_NO_PAD.encode(br#"{"sub":"human:acct_from_jwt","account_id":"acct_from_jwt"}"#);
        let token = format!("eyJhbGciOiJub25lIn0.{payload}.x");
        assert_eq!(
            account_id_from_operator_jwt(&token).as_deref(),
            Some("acct_from_jwt")
        );
    }

    /// 树根 commercial facts：已购 agentos_x → refresh 开权。
    #[tokio::test]
    async fn tree_root_facts_unlocks_office_for_main() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let _guard = env_lock();
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/root-commercial/facts"))
            .and(query_param("account_id", "acct_paid_1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "entitlements": [{
                    "product_line": "agentos_x",
                    "status": "paid_active",
                    "plan_id": "agentos_pro_monthly"
                }]
            })))
            .mount(&server)
            .await;

        let home = tmp_home();
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.principal_id = Some("human:pay".into());
        s.account_id = Some("acct_paid_1".into());
        s.email = Some("p@example.com".into());
        s.operator_session_token = Some("op-tok".into());
        s.office_unlocked = false;
        save_session(&home, &s).unwrap();

        std::env::set_var("AGENTX_TREE_ROOT_BASE", server.uri());
        std::env::set_var("AGENTX_ROOT_FACTS_TOKEN", "facts-tok");
        std::env::remove_var("AGENTX_OFFICE_UNLOCKED");
        std::env::remove_var("AGENTX_OFFICE_ENTITLEMENT_URL");

        let home2 = home.clone();
        let refreshed = tokio::task::spawn_blocking(move || refresh_office_unlock(&home2))
            .await
            .unwrap()
            .expect("refresh");
        assert!(refreshed.office_unlocked);
        assert!(home.join("office/unlocked.flag").is_file());

        std::env::remove_var("AGENTX_TREE_ROOT_BASE");
        std::env::remove_var("AGENTX_ROOT_FACTS_TOKEN");
        let _ = fs::remove_dir_all(&home);
    }

    /// 树根 facts 未购 → Main 仍锁。
    #[tokio::test]
    async fn tree_root_not_entitled_keeps_office_locked() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let _guard = env_lock();
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/root-commercial/facts"))
            .and(query_param("account_id", "acct_free_1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "entitlements": [{
                    "product_line": "website",
                    "status": "active",
                    "plan_id": "personal_free"
                }]
            })))
            .mount(&server)
            .await;

        let home = tmp_home();
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.principal_id = Some("human:free".into());
        s.account_id = Some("acct_free_1".into());
        s.email = Some("free@example.com".into());
        s.access_token = Some("tok".into());
        s.office_unlocked = false;
        save_session(&home, &s).unwrap();

        std::env::set_var("AGENTX_TREE_ROOT_BASE", server.uri());
        std::env::set_var("AGENTX_ROOT_FACTS_TOKEN", "facts-tok");
        std::env::remove_var("AGENTX_OFFICE_UNLOCKED");
        std::env::remove_var("AGENTX_OFFICE_ENTITLEMENT_URL");

        let home2 = home.clone();
        let refreshed = tokio::task::spawn_blocking(move || refresh_office_unlock(&home2))
            .await
            .unwrap()
            .expect("refresh");
        assert!(!refreshed.office_unlocked);
        // L0 全开（2026-08-04）：office_unlocked flag=false（树根未开权），但 office_usable 恒 true。
        assert!(refreshed.visibility().office_usable);
        assert!(refreshed.visibility().office_visible);

        std::env::remove_var("AGENTX_TREE_ROOT_BASE");
        std::env::remove_var("AGENTX_ROOT_FACTS_TOKEN");
        let _ = fs::remove_dir_all(&home);
    }

    /// 可选完整 URL 钩子（无 account_id 时仍可用）。
    #[tokio::test]
    async fn entitlement_url_unlocks_and_persists_flag() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let _guard = env_lock();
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
        std::env::remove_var("AGENTX_TREE_ROOT_BASE");
        std::env::remove_var("AGENTX_OFFICE_UNLOCKED");

        let home2 = home.clone();
        let ok = tokio::task::spawn_blocking(move || probe_office_unlocked_in_home(Some(&home2)))
            .await
            .unwrap();
        assert!(ok, "entitlement should unlock office");
        assert!(home.join("office/unlocked.flag").is_file());
        std::env::remove_var("AGENTX_OFFICE_ENTITLEMENT_URL");
        let _ = fs::remove_dir_all(&home);
    }

    /// 诚实 E2E：IM 无 account_id，operator JWT 提供 sub → facts 已购 → login 后 office_unlocked。
    #[tokio::test]
    async fn main_login_then_tree_root_facts_unlocks_without_seeded_account_id() {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let _guard = env_lock();
        let server = MockServer::start().await;
        let op_payload =
            URL_SAFE_NO_PAD.encode(br#"{"sub":"human:acct_e2e_paid","account_id":"acct_e2e_paid"}"#);
        let operator_jwt = format!("eyJhbGciOiJub25lIn0.{op_payload}.sig");

        Mock::given(method("POST"))
            .and(path("/api/v1/im/auth/account-login"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "principal_id": "human:e2e-user",
                "session_id": "sess-e2e",
                "refresh_token": "rt-e2e",
                "access_token": "",
                "token": "",
                "operator_session_token": operator_jwt
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/root-commercial/facts"))
            .and(query_param("account_id", "acct_e2e_paid"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "entitlements": [{
                    "product_line": "agentos_x",
                    "status": "paid_active",
                    "plan_id": "agentos_pro_monthly"
                }]
            })))
            .mount(&server)
            .await;

        let home = tmp_home();
        std::env::set_var("AGENTX_IM_API_BASE", server.uri());
        std::env::set_var("AGENTX_TREE_ROOT_BASE", server.uri());
        std::env::set_var("AGENTX_ROOT_FACTS_TOKEN", "facts-service-tok");
        std::env::remove_var("AGENTX_OFFICE_UNLOCKED");
        std::env::remove_var("AGENTX_OFFICE_ENTITLEMENT_URL");
        std::env::remove_var("AGENTX_ROOT_SESSION_BASE");

        let home2 = home.clone();
        let session = tokio::task::spawn_blocking(move || {
            login_main_with_im(&home2, "paid@example.com", "secret-pass")
        })
        .await
        .unwrap()
        .expect("login");

        assert_eq!(session.account_id.as_deref(), Some("acct_e2e_paid"));
        assert!(
            session.office_unlocked,
            "login must unlock via operator-JWT account_id + root-commercial/facts"
        );
        assert!(session.visibility().office_usable);
        assert!(home.join("office/unlocked.flag").is_file());

        std::env::remove_var("AGENTX_IM_API_BASE");
        std::env::remove_var("AGENTX_TREE_ROOT_BASE");
        std::env::remove_var("AGENTX_ROOT_FACTS_TOKEN");
        let _ = fs::remove_dir_all(&home);
    }

    /// IM account-login 成功路径（wiremock 假 IM）。
    #[tokio::test]
    async fn main_login_via_mock_im_account_login() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let _guard = env_lock();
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
        assert!(session.visibility().office_usable); // L0 全开：未付费也可用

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

        let _guard = env_lock();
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

        let _guard = env_lock();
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
