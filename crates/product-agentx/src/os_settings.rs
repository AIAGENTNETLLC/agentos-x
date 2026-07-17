//! 成熟 OS 设置门面：汇总会话 / 网络 / 防火墙 / 时间 / 主机名 / SSH / 用户 / 驱动 / Office。
//!
//! 产品真源（kent 2026-07-12）：
//! - **访客**可读系统设置、可改网络/主机名/时区/防火墙/SSH（系统运维能力）。
//! - **IM/Office** 仍走 `human_session` 可见性；Office 写操作仅 Main 且需 unlocked 才可用业务。
//! - 密码登录只经 IM account-login；本模块不碰密码表。

use crate::firstboot_apply::{FirstbootApplier, LocaleInput, NetworkInput, TimezoneInput};
use crate::human_session::{
    load_session, product_id_allowed, product_id_usable, SessionPublicView, SessionRole,
};
use crate::runtime::NetworkHealthChecker;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Serialize)]
pub struct OsSettingsSummary {
    pub hostname: String,
    pub kernel: String,
    pub uptime_seconds: Option<u64>,
    pub time_utc: String,
    pub time_local: String,
    pub timezone: String,
    pub locale: LocaleSettingsView,
    pub ssh: SshSettingsView,
    pub session: SessionPublicView,
    pub network: NetworkSettingsView,
    pub firewall: FirewallSettingsView,
    pub users_count: usize,
    pub drivers_loaded: usize,
    pub office: OfficeSettingsView,
    pub policy: SettingsPolicyView,
    pub notes: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct NetworkSettingsView {
    pub overall: String,
    pub dns_ok: bool,
    pub internet_ok: bool,
    pub platform_ok: bool,
    pub avg_latency_ms: Option<u64>,
    pub recommendations: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct FirewallSettingsView {
    pub table_name: String,
    pub applied_hint: String,
    pub preview_lines: usize,
}

#[derive(Debug, Serialize)]
pub struct OfficeSettingsView {
    pub visible: bool,
    pub usable: bool,
    pub lock_reason: Option<String>,
    pub unlocked_flag: bool,
}

#[derive(Debug, Serialize)]
pub struct LocaleSettingsView {
    pub lang: String,
    pub keymap: String,
}

#[derive(Debug, Serialize)]
pub struct SshSettingsView {
    pub unit: String,
    pub active: bool,
    pub enabled: Option<bool>,
    pub listen_hint: String,
}

/// 设置写操作门禁说明（给 UI/CLI 展示）。
#[derive(Debug, Serialize)]
pub struct SettingsPolicyView {
    pub system_write_allowed: bool,
    pub office_visible: bool,
    pub office_write_allowed: bool,
    pub im_visible: bool,
    pub role: String,
}

#[derive(Debug, thiserror::Error)]
pub enum OsSettingsError {
    #[error("{0}")]
    Msg(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
}

fn hostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("HOST"))
        .unwrap_or_else(|_| {
            Command::new("hostname")
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "agentos-x".into())
        })
}

fn kernel() -> String {
    Command::new("uname")
        .arg("-r")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".into())
}

fn uptime_seconds() -> Option<u64> {
    let data = std::fs::read_to_string("/proc/uptime").ok()?;
    let first = data.split_whitespace().next()?;
    first.parse::<f64>().ok().map(|f| f as u64)
}

fn local_time() -> String {
    Command::new("date")
        .arg("+%Y-%m-%d %H:%M:%S %Z")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| chrono::Local::now().to_rfc3339())
}

fn current_locale() -> LocaleSettingsView {
    let lang = std::fs::read_to_string("/etc/locale.conf")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| {
                    let l = l.trim();
                    l.strip_prefix("LANG=")
                        .map(|v| v.trim_matches('"').to_string())
                })
        })
        .or_else(|| std::env::var("LANG").ok())
        .unwrap_or_else(|| "C.UTF-8".into());
    let keymap = std::fs::read_to_string("/etc/vconsole.conf")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                let l = l.trim();
                l.strip_prefix("KEYMAP=")
                    .map(|v| v.trim_matches('"').to_string())
            })
        })
        .unwrap_or_else(|| "us".into());
    LocaleSettingsView { lang, keymap }
}

fn current_timezone() -> String {
    if let Ok(tz) = std::fs::read_to_string("/etc/timezone") {
        let t = tz.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    Command::new("timedatectl")
        .arg("show")
        .arg("-p")
        .arg("Timezone")
        .arg("--value")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "UTC".into())
}

fn systemctl_is_active(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["is-active", "--quiet", unit])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn systemctl_is_enabled(unit: &str) -> Option<bool> {
    let out = Command::new("systemctl")
        .args(["is-enabled", unit])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let t = text.trim();
    if t == "enabled" || t == "enabled-runtime" {
        Some(true)
    } else if t == "disabled" || t == "masked" {
        Some(false)
    } else {
        None
    }
}

/// 探测 sshd 单元名（Debian `ssh` / RHEL `sshd`）。
fn detect_ssh_unit() -> String {
    for u in ["ssh", "sshd"] {
        if systemctl_is_active(u)
            || Command::new("systemctl")
                .args(["cat", u])
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        {
            return u.to_string();
        }
    }
    "ssh".into()
}

pub fn ssh_status() -> SshSettingsView {
    let unit = detect_ssh_unit();
    let active = systemctl_is_active(&unit);
    let enabled = systemctl_is_enabled(&unit);
    SshSettingsView {
        unit: unit.clone(),
        active,
        enabled,
        listen_hint: if active {
            format!("{unit} active (typically :22)")
        } else {
            format!("{unit} inactive — enable via settings ssh-enable")
        },
    }
}

/// 系统类写操作：访客与主账号均允许（对标「机房先配网再切主账号」）。
pub fn system_write_allowed(_role: SessionRole) -> bool {
    true
}

/// Office 相关设置写：仅 Main 且产品可见（解锁另走 office_usable）。
pub fn office_settings_write_allowed(home: &Path) -> Result<(), OsSettingsError> {
    let session = load_session(home).map_err(|e| OsSettingsError::Msg(e.to_string()))?;
    if session.role != SessionRole::Main {
        return Err(OsSettingsError::Forbidden(
            "office settings require main session".into(),
        ));
    }
    if !product_id_allowed(&session, "office") {
        return Err(OsSettingsError::Forbidden("office not visible".into()));
    }
    Ok(())
}

fn policy_view(home: &Path) -> Result<SettingsPolicyView, OsSettingsError> {
    let session = load_session(home).map_err(|e| OsSettingsError::Msg(e.to_string()))?;
    let v = session.visibility();
    Ok(SettingsPolicyView {
        system_write_allowed: system_write_allowed(session.role),
        office_visible: v.office_visible,
        office_write_allowed: session.role == SessionRole::Main && v.office_visible,
        im_visible: v.im_visible,
        role: session.role.as_str().to_string(),
    })
}

/// 网络探测（`reqwest::blocking`）。
/// 调用约定：从 async 上下文必须经 `tokio::task::spawn_blocking` 再进本函数（CLI/API 已包）。
fn network_settings_view() -> NetworkSettingsView {
    let net = NetworkHealthChecker::new().run_checks_sync();
    NetworkSettingsView {
        overall: format!("{:?}", net.overall_status),
        dns_ok: net.dns_resolution_ok,
        internet_ok: net.internet_reachable,
        platform_ok: net.platform_reachable,
        avg_latency_ms: net.avg_latency_ms,
        recommendations: net.recommendations,
    }
}

/// 仅区域/键盘（不触网）。
pub fn locale_status() -> LocaleSettingsView {
    current_locale()
}

/// 汇总设置快照（只读，访客可用）。
pub fn settings_summary(home: &Path) -> Result<OsSettingsSummary, OsSettingsError> {
    let session = load_session(home).map_err(|e| OsSettingsError::Msg(e.to_string()))?;
    let vis = session.visibility();
    let network = network_settings_view();
    let fw_preview = agentx_mechanism::firewall::FirewallPolicy::new().render_nft_ruleset();
    let users_count = crate::user_management::list_users()
        .map(|u| u.len())
        .unwrap_or(0);
    let drivers_loaded = crate::driver_manager::lsmod()
        .map(|m| m.len())
        .unwrap_or(0);
    let unlocked_flag = home.join("office/unlocked.flag").is_file();
    let mut notes = vec![
        "guest may configure network/system/ssh/hostname/timezone/locale; IM/Office hidden for guest"
            .into(),
        "main: office visible-locked until paid/unlock flag".into(),
        "password login only via IM account-login".into(),
        "NO ISO bake without kent approval".into(),
    ];
    if vis.office_visible && !vis.office_usable {
        notes.push(
            "office locked: use agentx office-refresh or office-unlock --set after purchase".into(),
        );
    }
    Ok(OsSettingsSummary {
        hostname: hostname(),
        kernel: kernel(),
        uptime_seconds: uptime_seconds(),
        time_utc: chrono::Utc::now().to_rfc3339(),
        time_local: local_time(),
        timezone: current_timezone(),
        locale: current_locale(),
        ssh: ssh_status(),
        session: SessionPublicView::from(&session),
        network,
        firewall: FirewallSettingsView {
            table_name: "inet agentx_fw".into(),
            applied_hint: "use agentx firewall apply / settings firewall-apply".into(),
            preview_lines: fw_preview.lines().count(),
        },
        users_count,
        drivers_loaded,
        office: OfficeSettingsView {
            visible: vis.office_visible,
            usable: vis.office_usable,
            lock_reason: vis.office_lock_reason,
            unlocked_flag,
        },
        policy: policy_view(home)?,
        notes,
    })
}

/// 防火墙规则预览文本。
pub fn firewall_preview() -> String {
    agentx_mechanism::firewall::FirewallPolicy::new().render_nft_ruleset()
}

/// 应用防火墙策略（系统能力：访客也允许）。
/// 产品默认始终放行 TCP/22（SSH 远程入口）；其它端口仍 default-deny。
pub fn firewall_apply() -> Result<(), OsSettingsError> {
    use agentx_mechanism::firewall::InboundAllow;
    let policy = agentx_mechanism::firewall::FirewallPolicy::new()
        .with_inbound(InboundAllow::tcp(22, "AgentOS X SSH remote access"));
    agentx_mechanism::firewall::apply_firewall_policy(&policy)
        .map_err(|e| OsSettingsError::Msg(e.to_string()))
}

/// 设置主机名（访客可）：`hostnamectl` + 写 `/etc/hostname` best-effort。
pub fn set_hostname(name: &str) -> Result<(), OsSettingsError> {
    let name = name.trim();
    if name.is_empty()
        || name.len() > 63
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        || name.starts_with('-')
        || name.ends_with('-')
    {
        return Err(OsSettingsError::Msg(
            "invalid hostname (1-63 chars, alnum/.-, no leading/trailing -)".into(),
        ));
    }
    let status = Command::new("hostnamectl")
        .args(["set-hostname", name])
        .status()
        .map_err(|e| OsSettingsError::Msg(format!("hostnamectl: {e}")))?;
    if !status.success() {
        // fallback: write /etc/hostname + hostname command
        std::fs::write("/etc/hostname", format!("{name}\n"))
            .map_err(|e| OsSettingsError::Msg(format!("write /etc/hostname: {e}")))?;
        let _ = Command::new("hostname").arg(name).status();
    }
    Ok(())
}

/// 设置时区（访客可）：复用 firstboot `write_timezone`。
pub fn set_timezone(home: &Path, tz: &str) -> Result<(), OsSettingsError> {
    let mut applier = FirstbootApplier::new(Some(home.to_path_buf()));
    applier
        .write_timezone(&TimezoneInput {
            tz: tz.trim().to_string(),
        })
        .map_err(|e| OsSettingsError::Msg(e.to_string()))?;
    Ok(())
}

/// 设置区域与键盘布局（访客可）：复用 firstboot `write_locale_config`。
pub fn set_locale(home: &Path, locale: &str, keymap: &str) -> Result<(), OsSettingsError> {
    let locale = locale.trim();
    let keymap = keymap.trim();
    if locale.is_empty() || keymap.is_empty() {
        return Err(OsSettingsError::Msg(
            "locale and keymap required (e.g. zh_CN.UTF-8 + cn)".into(),
        ));
    }
    // 防路径穿越：locale/keymap 仅允许常见字符
    let ok = |s: &str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '@'))
    };
    if !ok(locale) || !ok(keymap) {
        return Err(OsSettingsError::Msg("invalid locale or keymap charset".into()));
    }
    let mut applier = FirstbootApplier::new(Some(home.to_path_buf()));
    applier
        .write_locale_config(&LocaleInput {
            locale: locale.to_string(),
            keymap: keymap.to_string(),
        })
        .map_err(|e| OsSettingsError::Msg(e.to_string()))?;
    Ok(())
}

/// 从语言代码联动 locale（zh-CN / en）。
pub fn set_locale_from_language(home: &Path, language: &str) -> Result<(), OsSettingsError> {
    let input = LocaleInput::from_language(language);
    set_locale(home, &input.locale, &input.keymap)
}

/// 应用网络配置（访客可）：DHCP / Static / Wi-Fi → firstboot applier。
pub fn apply_network(home: &Path, net: NetworkInput) -> Result<PathBuf, OsSettingsError> {
    let mut applier = FirstbootApplier::new(Some(home.to_path_buf()));
    applier
        .write_network_config(&net)
        .map_err(|e| OsSettingsError::Msg(e.to_string()))
}

/// 启用并启动 SSH（访客可 — Server 机房首启主路径）。
pub fn ssh_enable() -> Result<SshSettingsView, OsSettingsError> {
    let unit = detect_ssh_unit();
    for args in [
        vec!["enable", "--now", unit.as_str()],
        vec!["start", unit.as_str()],
    ] {
        let _ = Command::new("systemctl").args(&args).status();
    }
    Ok(ssh_status())
}

/// 停止 SSH（访客可；生产慎用）。
pub fn ssh_disable() -> Result<SshSettingsView, OsSettingsError> {
    let unit = detect_ssh_unit();
    let _ = Command::new("systemctl")
        .args(["disable", "--now", unit.as_str()])
        .status();
    Ok(ssh_status())
}

/// 用户列表摘要（不含密码）。
#[derive(Debug, Serialize)]
pub struct UserListItem {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: String,
    pub shell: String,
}

pub fn list_users_safe() -> Result<Vec<UserListItem>, OsSettingsError> {
    let users = crate::user_management::list_users().map_err(|e| OsSettingsError::Msg(e.to_string()))?;
    Ok(users
        .into_iter()
        .map(|u| UserListItem {
            name: u.name,
            uid: u.uid,
            gid: u.gid,
            home: u.home,
            shell: u.shell,
        })
        .collect())
}

/// API/CLI 网络写 body。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum NetworkApplyRequest {
    Dhcp,
    Static {
        ip: String,
        prefix_len: u8,
        gateway: String,
        #[serde(default)]
        dns: Vec<String>,
    },
    Wifi {
        ssid: String,
        #[serde(default)]
        password: String,
    },
}

impl From<NetworkApplyRequest> for NetworkInput {
    fn from(r: NetworkApplyRequest) -> Self {
        match r {
            NetworkApplyRequest::Dhcp => NetworkInput::Dhcp,
            NetworkApplyRequest::Static {
                ip,
                prefix_len,
                gateway,
                dns,
            } => NetworkInput::Static {
                ip,
                prefix_len,
                gateway,
                dns,
            },
            NetworkApplyRequest::Wifi { ssid, password } => NetworkInput::Wifi { ssid, password },
        }
    }
}

/// Office 锁态摘要（访客会得到 visible=false）。
pub fn office_status(home: &Path) -> Result<OfficeSettingsView, OsSettingsError> {
    let s = settings_summary(home)?;
    Ok(s.office)
}

/// 确认 Office 业务可用（写/dispatch 前）；否则 Forbidden。
pub fn require_office_usable(home: &Path) -> Result<(), OsSettingsError> {
    let session = load_session(home).map_err(|e| OsSettingsError::Msg(e.to_string()))?;
    if !product_id_usable(&session, "office") {
        if session.role != SessionRole::Main {
            return Err(OsSettingsError::Forbidden(
                "office requires main session".into(),
            ));
        }
        return Err(OsSettingsError::Forbidden(
            "office_locked_purchase_required".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn summary_guest_default() {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("ax-settings-{n}"));
        let _ = std::fs::create_dir_all(&home);
        let s = settings_summary(&home).unwrap();
        assert_eq!(s.session.role, crate::human_session::SessionRole::Guest);
        assert!(!s.office.visible);
        assert!(s.policy.system_write_allowed);
        assert!(!s.policy.office_write_allowed);
        assert!(!s.timezone.is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn hostname_validation_rejects_empty() {
        assert!(set_hostname("").is_err());
        assert!(set_hostname("../etc").is_err());
        assert!(set_hostname("bad host").is_err());
    }

    #[test]
    fn office_settings_forbidden_for_guest() {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("ax-settings-off-{n}"));
        let _ = std::fs::create_dir_all(&home);
        let err = office_settings_write_allowed(&home).unwrap_err();
        assert!(matches!(err, OsSettingsError::Forbidden(_)));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn network_request_maps() {
        let r = NetworkApplyRequest::Dhcp;
        let n: NetworkInput = r.into();
        assert!(matches!(n, NetworkInput::Dhcp));
    }

    #[test]
    fn locale_charset_rejects_path_traversal() {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("ax-loc-{n}"));
        let _ = std::fs::create_dir_all(&home);
        assert!(set_locale(&home, "../etc/passwd", "us").is_err());
        assert!(set_locale(&home, "zh_CN.UTF-8", "cn;rm").is_err());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn system_write_allowed_for_guest() {
        assert!(system_write_allowed(SessionRole::Guest));
        assert!(system_write_allowed(SessionRole::Main));
    }
}
