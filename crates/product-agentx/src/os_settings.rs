//! 成熟 OS 设置门面：汇总会话 / 网络 / 防火墙 / 时间 / 主机名 / SSH / 用户 / 驱动 / Office。
//!
//! 产品真源（kent 2026-07-12）：
//! - **访客**可读系统设置、可改网络/主机名/时区/防火墙/SSH（系统运维能力）。
//! - **IM/Office** 仍走 `human_session` 可见性；Office 写操作仅 Main 且需 unlocked 才可用业务。
//! - 密码登录只经 IM account-login；本模块不碰密码表。

use crate::firstboot_apply::{FirstbootApplier, LocaleInput, NetworkInput, TimezoneInput};
use crate::human_session::{
    load_session_with_im_fallback as load_session, product_id_allowed, product_id_usable,
    SessionPublicView, SessionRole,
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

/// 单网卡详情（产品网络页列表）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkInterfaceView {
    pub name: String,
    /// ethernet | wifi | loopback | other
    pub iface_type: String,
    pub state: String,
    pub addresses: Vec<String>,
    pub mac: Option<String>,
}

/// 完整网络详情（GET /settings/network 扩展体）。
#[derive(Debug, Serialize)]
pub struct NetworkDetailView {
    pub overall: String,
    pub dns_ok: bool,
    pub internet_ok: bool,
    pub platform_ok: bool,
    pub avg_latency_ms: Option<u64>,
    pub recommendations: Vec<String>,
    pub interfaces: Vec<NetworkInterfaceView>,
    /// 首选可 SSH 的非回环 IPv4
    pub primary_ip: Option<String>,
    pub dns: Vec<String>,
    pub gateway: Option<String>,
}

/// 本机地址列表（SSH 页 / 连接命令）。
#[derive(Debug, Serialize)]
pub struct HostAddressesView {
    pub addresses: Vec<String>,
    pub primary_ip: Option<String>,
    pub hostname: String,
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

fn classify_iface(name: &str) -> String {
    let n = name.to_ascii_lowercase();
    if n == "lo" || n.starts_with("lo:") {
        "loopback".into()
    } else if n.starts_with("wl") || n.starts_with("wlan") || n.starts_with("wifi") {
        "wifi".into()
    } else if n.starts_with("en")
        || n.starts_with("eth")
        || n.starts_with("em")
        || n.starts_with("p")
        || n.starts_with("eno")
        || n.starts_with("ens")
        || n.starts_with("enp")
    {
        "ethernet".into()
    } else {
        "other".into()
    }
}

/// 解析 `ip -j addr`；失败则回退 `ip -br addr` / `hostname -I`。
pub fn list_network_interfaces() -> Vec<NetworkInterfaceView> {
    if let Some(list) = list_ifaces_from_ip_json() {
        return list;
    }
    if let Some(list) = list_ifaces_from_ip_br() {
        return list;
    }
    // last resort: hostname -I as a single pseudo interface
    let addrs = host_ipv4_list();
    if addrs.is_empty() {
        return Vec::new();
    }
    vec![NetworkInterfaceView {
        name: "default".into(),
        iface_type: "ethernet".into(),
        state: "unknown".into(),
        addresses: addrs,
        mac: None,
    }]
}

fn list_ifaces_from_ip_json() -> Option<Vec<NetworkInterfaceView>> {
    let out = Command::new("ip")
        .args(["-j", "addr"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let arr = v.as_array()?;
    let mut list = Vec::new();
    for item in arr {
        let name = item
            .get("ifname")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            continue;
        }
        let state = item
            .get("operstate")
            .and_then(|x| x.as_str())
            .unwrap_or("unknown")
            .to_string();
        let mac = item
            .get("address")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());
        let mut addresses = Vec::new();
        if let Some(addr_info) = item.get("addr_info").and_then(|x| x.as_array()) {
            for a in addr_info {
                let family = a.get("family").and_then(|x| x.as_str()).unwrap_or("");
                if family != "inet" && family != "inet6" {
                    continue;
                }
                let local = a.get("local").and_then(|x| x.as_str()).unwrap_or("");
                if local.is_empty() {
                    continue;
                }
                let prefix = a
                    .get("prefixlen")
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0);
                addresses.push(format!("{local}/{prefix}"));
            }
        }
        list.push(NetworkInterfaceView {
            iface_type: classify_iface(&name),
            name,
            state,
            addresses,
            mac,
        });
    }
    Some(list)
}

fn list_ifaces_from_ip_br() -> Option<Vec<NetworkInterfaceView>> {
    let out = Command::new("ip")
        .args(["-br", "addr"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut list = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 2 {
            continue;
        }
        let name = parts[0].to_string();
        let state = parts[1].to_string();
        let addresses = parts[2..].iter().map(|s| s.to_string()).collect();
        list.push(NetworkInterfaceView {
            iface_type: classify_iface(&name),
            name,
            state,
            addresses,
            mac: None,
        });
    }
    if list.is_empty() {
        None
    } else {
        Some(list)
    }
}

fn host_ipv4_list() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(o) = Command::new("hostname").args(["-I"]).output() {
        if o.status.success() {
            if let Ok(s) = String::from_utf8(o.stdout) {
                for tok in s.split_whitespace() {
                    // prefer IPv4
                    if tok.contains('.') && !tok.contains(':') {
                        out.push(tok.to_string());
                    }
                }
            }
        }
    }
    if out.is_empty() {
        for iface in list_ifaces_from_ip_json().into_iter().flatten() {
            for a in iface.addresses {
                if let Some(ip) = a.split('/').next() {
                    if ip.contains('.') && !ip.starts_with("127.") {
                        out.push(ip.to_string());
                    }
                }
            }
        }
    }
    out
}

fn read_resolv_dns() -> Vec<String> {
    std::fs::read_to_string("/etc/resolv.conf")
        .ok()
        .map(|s| {
            s.lines()
                .filter_map(|l| {
                    let l = l.trim();
                    l.strip_prefix("nameserver ")
                        .map(|v| v.trim().to_string())
                        .filter(|v| !v.is_empty())
                })
                .collect()
        })
        .unwrap_or_default()
}

fn read_default_gateway() -> Option<String> {
    let out = Command::new("ip")
        .args(["route", "show", "default"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    // default via 192.168.1.1 dev eth0
    for line in text.lines() {
        let mut it = line.split_whitespace();
        while let Some(tok) = it.next() {
            if tok == "via" {
                return it.next().map(|s| s.to_string());
            }
        }
    }
    None
}

/// 完整网络详情（含网卡列表 / 主 IP / DNS / 网关）。
pub fn network_detail() -> NetworkDetailView {
    let base = network_settings_view();
    let interfaces = list_network_interfaces();
    let primary_ip = host_ipv4_list().into_iter().next().or_else(|| {
        interfaces.iter().find_map(|i| {
            if i.iface_type == "loopback" {
                return None;
            }
            i.addresses.iter().find_map(|a| {
                let ip = a.split('/').next().unwrap_or("");
                if ip.contains('.') && !ip.starts_with("127.") {
                    Some(ip.to_string())
                } else {
                    None
                }
            })
        })
    });
    NetworkDetailView {
        overall: base.overall,
        dns_ok: base.dns_ok,
        internet_ok: base.internet_ok,
        platform_ok: base.platform_ok,
        avg_latency_ms: base.avg_latency_ms,
        recommendations: base.recommendations,
        interfaces,
        primary_ip,
        dns: read_resolv_dns(),
        gateway: read_default_gateway(),
    }
}

/// 本机地址（SSH 连接命令用）。
pub fn host_addresses() -> HostAddressesView {
    let addresses = host_ipv4_list();
    let primary_ip = addresses.first().cloned();
    HostAddressesView {
        addresses,
        primary_ip,
        hostname: hostname(),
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
        "main: office L0 全开（所有能力可用，不做 L1 分档）".into(),
        "password login only via IM account-login".into(),
        "NO ISO bake without kent approval".into(),
    ];
    // L0 全开（2026-08-04）：office_usable 恒 true for Main——此分支仅对未来 L1 分档恢复时生效。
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
    if !settings_direct_mode() {
        return run_privileged(&["firewall-apply"]);
    }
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
    if !settings_direct_mode() {
        return run_privileged(&["set-hostname", "--name", name]);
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
    let tz = tz.trim();
    if !settings_direct_mode() {
        return run_privileged(&["set-timezone", "--tz", tz]);
    }
    let mut applier = FirstbootApplier::new(Some(home.to_path_buf()));
    applier
        .write_timezone(&TimezoneInput {
            tz: tz.to_string(),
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
    if !settings_direct_mode() {
        return run_privileged(&["set-language", "--language", language.trim()]);
    }
    let input = LocaleInput::from_language(language);
    set_locale(home, &input.locale, &input.keymap)
}

/// 特权助手路径（Desktop 烤入；sudoers NOPASSWD for agentx）。
pub const PRIVILEGED_SETTINGS_HELPER: &str = "/usr/local/lib/agentos-x/privileged-settings";

/// 已是 root 或 helper 内（`AGENTX_SETTINGS_DIRECT=1`）→ 直接写系统；否则 sudo -n helper。
fn settings_direct_mode() -> bool {
    if std::env::var_os("AGENTX_SETTINGS_DIRECT").is_some() {
        return true;
    }
    Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim() == "0")
        .unwrap_or(false)
}

fn run_privileged(args: &[&str]) -> Result<(), OsSettingsError> {
    if !Path::new(PRIVILEGED_SETTINGS_HELPER).is_file() {
        return Err(OsSettingsError::Msg(format!(
            "缺少特权助手 {PRIVILEGED_SETTINGS_HELPER}（烤盘未安装）；无法以非 root 改系统设置"
        )));
    }
    let output = Command::new("sudo")
        .args(["-n", PRIVILEGED_SETTINGS_HELPER])
        .args(args)
        .output()
        .map_err(|e| {
            OsSettingsError::Msg(format!(
                "无法调用特权助手（sudo -n）：{e}。请确认 sudoers 已允许 agentx"
            ))
        })?;
    if output.status.success() {
        return Ok(());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = format!("{} {}", stdout.trim(), stderr.trim())
        .trim()
        .to_string();
    Err(OsSettingsError::Msg(if detail.is_empty() {
        format!(
            "特权操作失败：{}（exit {}）",
            args.join(" "),
            output.status
        )
    } else {
        format!("特权操作失败：{detail}")
    }))
}

/// 应用网络配置（访客可）：DHCP / Static / Wi-Fi → firstboot applier。
/// 非 root 时经 privileged-settings 提权写入 NM / networkd。
pub fn apply_network(home: &Path, net: NetworkInput) -> Result<PathBuf, OsSettingsError> {
    if !settings_direct_mode() {
        match &net {
            NetworkInput::Dhcp => {
                run_privileged(&["apply-network-dhcp"])?;
                return Ok(PathBuf::from(PRIVILEGED_SETTINGS_HELPER));
            }
            NetworkInput::Static {
                ip,
                prefix_len,
                gateway,
                dns,
            } => {
                let pl = prefix_len.to_string();
                let mut owned: Vec<String> = vec![
                    "apply-network-static".into(),
                    "--ip".into(),
                    ip.clone(),
                    "--prefix-len".into(),
                    pl,
                    "--gateway".into(),
                    gateway.clone(),
                ];
                for d in dns {
                    owned.push("--dns".into());
                    owned.push(d.clone());
                }
                let args: Vec<&str> = owned.iter().map(|s| s.as_str()).collect();
                run_privileged(&args)?;
                return Ok(PathBuf::from(PRIVILEGED_SETTINGS_HELPER));
            }
            NetworkInput::Wifi { ssid, password } => {
                let _ = (ssid, password);
                return Err(OsSettingsError::Msg(
                    "Wi-Fi 配置请使用系统设置或：sudo agentx settings apply-network --mode wifi --ssid …"
                        .into(),
                ));
            }
        }
    }
    let mut applier = FirstbootApplier::new(Some(home.to_path_buf()));
    applier
        .write_network_config(&net)
        .map_err(|e| OsSettingsError::Msg(e.to_string()))
}

/// 产品默认 SSH 配置 drop-in（与烤盘 `99-agentos-x-ssh.conf` 一致）。
pub const SSH_PRODUCT_DROPIN: &str = "/etc/ssh/sshd_config.d/99-agentos-x-ssh.conf";
pub const SSH_PRODUCT_USER: &str = "agentx";
pub const SSH_PRODUCT_PASSWORD_HINT: &str = "agentx";
pub const SSH_PRODUCT_PORT: u16 = 22;

/// 写入密码登录 + root 登录允许（best-effort；无权限时仍尝试 enable）。
pub fn ensure_ssh_product_conf() -> Result<(), OsSettingsError> {
    let conf = "\
# AgentOS X product defaults — do not remove
PasswordAuthentication yes
KbdInteractiveAuthentication yes
PermitRootLogin yes
PubkeyAuthentication yes
";
    if let Some(parent) = Path::new(SSH_PRODUCT_DROPIN).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(SSH_PRODUCT_DROPIN, conf).map_err(|e| {
        OsSettingsError::Msg(format!(
            "无法写入 SSH 产品配置 {SSH_PRODUCT_DROPIN}: {e}（需要 root/权限）"
        ))
    })?;
    Ok(())
}

/// 启用并启动 SSH（访客可 — Server 机房首启主路径）。
/// 同时保证产品 drop-in（密码 SSH + PermitRootLogin）。
/// 非 root 经 privileged-settings 提权。
pub fn ssh_enable() -> Result<SshSettingsView, OsSettingsError> {
    if !settings_direct_mode() {
        run_privileged(&["ssh-enable"])?;
        return Ok(ssh_status());
    }
    let _ = ensure_ssh_product_conf();
    let unit = detect_ssh_unit();
    for args in [
        vec!["enable", "--now", unit.as_str()],
        vec!["start", unit.as_str()],
    ] {
        let _ = Command::new("systemctl")
            .args(&args)
            .status()
            .map_err(|e| OsSettingsError::Msg(format!("systemctl {:?}: {e}", args)))?;
    }
    let _ = Command::new("systemctl")
        .args(["reload-or-restart", unit.as_str()])
        .status();
    let st = ssh_status();
    if !st.active {
        return Err(OsSettingsError::Msg(format!(
            "SSH 单元 {} 未能进入 active；请检查 systemctl status {} 与产品配置 {}",
            st.unit, st.unit, SSH_PRODUCT_DROPIN
        )));
    }
    Ok(st)
}

/// 重启 SSH 服务（访客可）。非 root 经 privileged-settings。
pub fn ssh_restart() -> Result<SshSettingsView, OsSettingsError> {
    if !settings_direct_mode() {
        run_privileged(&["ssh-restart"])?;
        return Ok(ssh_status());
    }
    let _ = ensure_ssh_product_conf();
    let unit = detect_ssh_unit();
    let status = Command::new("systemctl")
        .args(["restart", unit.as_str()])
        .status()
        .map_err(|e| OsSettingsError::Msg(format!("systemctl restart {unit}: {e}")))?;
    if !status.success() {
        return Err(OsSettingsError::Msg(format!(
            "systemctl restart {unit} 失败（exit {status}）"
        )));
    }
    Ok(ssh_status())
}

/// 停止 SSH（访客可；生产慎用）。
pub fn ssh_disable() -> Result<SshSettingsView, OsSettingsError> {
    if !settings_direct_mode() {
        let _ = run_privileged(&["ssh-disable"]);
    }
    let unit = detect_ssh_unit();
    let _ = Command::new("systemctl")
        .args(["disable", "--now", unit.as_str()])
        .status();
    Ok(ssh_status())
}

/// SSH 产品页聚合：状态 + 本机 IP + 默认账号文案。
#[derive(Debug, Serialize)]
pub struct SshProductView {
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

pub fn ssh_product_view() -> SshProductView {
    let st = ssh_status();
    let host = host_addresses();
    let ip = host.primary_ip.clone().unwrap_or_else(|| "<本机IP>".into());
    SshProductView {
        unit: st.unit,
        active: st.active,
        enabled: st.enabled,
        listen_hint: st.listen_hint,
        port: SSH_PRODUCT_PORT,
        primary_ip: host.primary_ip,
        addresses: host.addresses,
        username: SSH_PRODUCT_USER.into(),
        password_hint: SSH_PRODUCT_PASSWORD_HINT.into(),
        root_username: "root".into(),
        root_password_hint: SSH_PRODUCT_PASSWORD_HINT.into(),
        connect_command: format!("ssh {}@{}", SSH_PRODUCT_USER, ip),
        notes: vec![
            "系统登录默认 agentx / agentx；root / agentx（与烤盘一致）".into(),
            "与网站 IM 主账号登录分离：SSH 是系统远程入口".into(),
            "改密：在终端执行 passwd".into(),
        ],
    }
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
        let r2 = NetworkApplyRequest::Static {
            ip: "192.0.2.10".into(),
            prefix_len: 24,
            gateway: "192.168.1.1".into(),
            dns: vec!["1.1.1.1".into()],
        };
        let n2: NetworkInput = r2.into();
        match n2 {
            NetworkInput::Static {
                ip,
                prefix_len,
                gateway,
                dns,
            } => {
                assert_eq!(ip, "192.0.2.10");
                assert_eq!(prefix_len, 24);
                assert_eq!(gateway, "192.168.1.1");
                assert_eq!(dns, vec!["1.1.1.1".to_string()]);
            }
            _ => panic!("expected static"),
        }
    }

    #[test]
    fn classify_iface_basics() {
        assert_eq!(classify_iface("lo"), "loopback");
        assert_eq!(classify_iface("wlan0"), "wifi");
        assert_eq!(classify_iface("enp3s0"), "ethernet");
    }

    #[test]
    fn ssh_product_view_has_credentials() {
        let v = ssh_product_view();
        assert_eq!(v.username, "agentx");
        assert_eq!(v.password_hint, "agentx");
        assert_eq!(v.port, 22);
        assert!(v.connect_command.starts_with("ssh agentx@"));
    }

    #[test]
    fn apply_network_dry_run_writes_under_temp_root() {
        // Drive real FirstbootApplier dry-run path (not a reimplementation).
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ax-net-dry-{n}"));
        let _ = std::fs::create_dir_all(&root);
        std::env::set_var("AGENTX_INSTALL_DRY_RUN", "1");
        std::env::set_var("AGENTX_SETTINGS_DIRECT", "1");
        // dry-run applier uses for_dry_run / new with dry env
        let mut applier = crate::firstboot_apply::FirstbootApplier::new_dry_run(&root);
        let path = applier
            .write_network_config(&NetworkInput::Dhcp)
            .expect("dry-run dhcp write");
        assert!(path.exists(), "network unit must be written: {path:?}");
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(
            body.contains("DHCP=yes") || body.contains("dhcp") || body.to_ascii_lowercase().contains("dhcp"),
            "dhcp content missing: {body}"
        );
        let path2 = applier
            .write_network_config(&NetworkInput::Static {
                ip: "10.0.0.50".into(),
                prefix_len: 24,
                gateway: "10.0.0.1".into(),
                dns: vec!["1.1.1.1".into()],
            })
            .expect("dry-run static write");
        let body2 = std::fs::read_to_string(&path2).unwrap();
        assert!(body2.contains("10.0.0.50"), "static ip missing: {body2}");
        std::env::remove_var("AGENTX_INSTALL_DRY_RUN");
        std::env::remove_var("AGENTX_SETTINGS_DIRECT");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn settings_direct_mode_respects_env() {
        std::env::remove_var("AGENTX_SETTINGS_DIRECT");
        // without env, direct mode is only true if root (test process usually not)
        let before = settings_direct_mode();
        std::env::set_var("AGENTX_SETTINGS_DIRECT", "1");
        assert!(settings_direct_mode(), "DIRECT env must force direct mode");
        std::env::remove_var("AGENTX_SETTINGS_DIRECT");
        // restore observation
        let _ = before;
    }

    #[test]
    fn run_privileged_missing_helper_errors_clearly() {
        std::env::remove_var("AGENTX_SETTINGS_DIRECT");
        // only meaningful when not root and helper path absent or unusable
        if settings_direct_mode() {
            return; // running as root in CI — skip
        }
        // helper path is fixed; if present on this machine, still OK to call with bad verb
        if !std::path::Path::new(PRIVILEGED_SETTINGS_HELPER).is_file() {
            let err = run_privileged(&["ssh-enable"]).unwrap_err();
            let msg = err.to_string();
            assert!(
                msg.contains("特权") || msg.contains("helper") || msg.contains("缺少"),
                "expected Chinese privilege error, got {msg}"
            );
        }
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
