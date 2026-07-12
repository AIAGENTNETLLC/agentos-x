//! 成熟 OS 设置门面：汇总会话 / 网络 / 防火墙 / 时间 / 用户 / 驱动 / Office 状态。
//!
//! 访客可读系统设置、可改网络类（由调用方策略）；IM/Office 仍走 human_session 可见性。

use crate::human_session::{load_session, SessionPublicView};
use crate::runtime::NetworkHealthChecker;
use serde::Serialize;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Serialize)]
pub struct OsSettingsSummary {
    pub hostname: String,
    pub kernel: String,
    pub uptime_seconds: Option<u64>,
    pub time_utc: String,
    pub time_local: String,
    pub session: SessionPublicView,
    pub network: NetworkSettingsView,
    pub firewall: FirewallSettingsView,
    pub users_count: usize,
    pub drivers_loaded: usize,
    pub office: OfficeSettingsView,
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

#[derive(Debug, thiserror::Error)]
pub enum OsSettingsError {
    #[error("{0}")]
    Msg(String),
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

/// 汇总设置快照（只读，访客可用）。
pub fn settings_summary(home: &Path) -> Result<OsSettingsSummary, OsSettingsError> {
    let session = load_session(home).map_err(|e| OsSettingsError::Msg(e.to_string()))?;
    let vis = session.visibility();
    let net = NetworkHealthChecker::new().run_checks_sync();
    let fw_preview = agentx_mechanism::firewall::FirewallPolicy::new().render_nft_ruleset();
    let users_count = crate::user_management::list_users()
        .map(|u| u.len())
        .unwrap_or(0);
    let drivers_loaded = crate::driver_manager::lsmod()
        .map(|m| m.len())
        .unwrap_or(0);
    let unlocked_flag = home.join("office/unlocked.flag").is_file();
    let mut notes = vec![
        "guest may configure network/system; IM/Office hidden for guest".into(),
        "main: office visible-locked until paid/unlock flag".into(),
        "password login only via IM account-login".into(),
        "NO ISO bake without kent approval".into(),
    ];
    if vis.office_visible && !vis.office_usable {
        notes.push("office locked: use agentx office-refresh or office-unlock --set after purchase".into());
    }
    Ok(OsSettingsSummary {
        hostname: hostname(),
        kernel: kernel(),
        uptime_seconds: uptime_seconds(),
        time_utc: chrono::Utc::now().to_rfc3339(),
        time_local: local_time(),
        session: SessionPublicView::from(&session),
        network: NetworkSettingsView {
            overall: format!("{:?}", net.overall_status),
            dns_ok: net.dns_resolution_ok,
            internet_ok: net.internet_reachable,
            platform_ok: net.platform_reachable,
            avg_latency_ms: net.avg_latency_ms,
            recommendations: net.recommendations,
        },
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
        notes,
    })
}

/// 防火墙规则预览文本。
pub fn firewall_preview() -> String {
    agentx_mechanism::firewall::FirewallPolicy::new().render_nft_ruleset()
}

/// 应用防火墙策略（系统能力：访客也允许，真源允许系统配置）。
pub fn firewall_apply() -> Result<(), OsSettingsError> {
    let policy = agentx_mechanism::firewall::FirewallPolicy::new();
    agentx_mechanism::firewall::apply_firewall_policy(&policy)
        .map_err(|e| OsSettingsError::Msg(e.to_string()))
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
        let _ = std::fs::remove_dir_all(&home);
    }
}
