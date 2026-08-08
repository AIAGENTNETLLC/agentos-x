//! Users — getent/id / AccountsService presence (shipped).

use super::common::{run_cmd, run_cmd_loose, which, HostError};
use std::io::IsTerminal;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserEntry {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub gecos: String,
    pub home: String,
    pub shell: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsersState {
    pub backend: String,
    pub current_user: String,
    pub current_uid: u32,
    pub human_users: Vec<UserEntry>,
    pub accounts_service: bool,
    pub summary: String,
}

/// Parse one passwd line (shipped).
pub fn parse_passwd_line(line: &str) -> Option<UserEntry> {
    let parts: Vec<&str> = line.split(':').collect();
    if parts.len() < 7 {
        return None;
    }
    let uid: u32 = parts[2].parse().ok()?;
    let gid: u32 = parts[3].parse().ok()?;
    Some(UserEntry {
        name: parts[0].to_string(),
        uid,
        gid,
        gecos: parts[4].to_string(),
        home: parts[5].to_string(),
        shell: parts[6].to_string(),
    })
}

/// Human login users: uid >= 1000, shell not nologin/false (shipped pure).
pub fn filter_human_users(all: &[UserEntry]) -> Vec<UserEntry> {
    all.iter()
        .filter(|u| {
            u.uid >= 1000
                && u.uid < 65534
                && !u.shell.contains("nologin")
                && !u.shell.ends_with("/false")
                && u.name != "nobody"
        })
        .cloned()
        .collect()
}

pub fn users_summary(current: &str, humans: &[UserEntry]) -> String {
    if crate::i18n::ui_lang() == crate::i18n::UiLang::En {
        format!("Current: {current} · {} login user(s)", humans.len())
    } else {
        format!("当前：{current} · 本机登录用户 {}", humans.len())
    }
}

fn accounts_service_present() -> bool {
    if which("busctl").is_none() {
        return false;
    }
    run_cmd_loose(
        "busctl",
        &["--system", "status", "org.freedesktop.Accounts"],
    )
    .map(|(c, o, e)| {
        c == 0
            || o.to_ascii_lowercase().contains("pid")
            || (!e.to_ascii_lowercase().contains("could not") && !o.is_empty())
    })
    .unwrap_or(false)
}

pub fn probe_users() -> Result<UsersState, HostError> {
    let mut current_user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| "unknown".into());
    let mut current_uid = 0u32;
    if which("id").is_some() {
        if let Ok(out) = run_cmd("id", &["-u"]) {
            current_uid = out.trim().parse().unwrap_or(0);
        }
        if current_user == "unknown" {
            if let Ok(out) = run_cmd("id", &["-un"]) {
                current_user = out.trim().to_string();
            }
        }
    }

    let mut all = Vec::new();
    let backend;
    if which("getent").is_some() {
        let out = run_cmd("getent", &["passwd"])?;
        for line in out.lines() {
            if let Some(u) = parse_passwd_line(line) {
                all.push(u);
            }
        }
        backend = "getent/passwd".to_string();
    } else if let Ok(raw) = std::fs::read_to_string("/etc/passwd") {
        for line in raw.lines() {
            if let Some(u) = parse_passwd_line(line) {
                all.push(u);
            }
        }
        backend = "/etc/passwd".to_string();
    } else {
        return Err(HostError::new(crate::i18n::tr(
            "用户后端不可用（无 getent 且无法读 /etc/passwd）",
            "Users backend unavailable (no getent and cannot read /etc/passwd)",
        )));
    }

    let human_users = filter_human_users(&all);
    let accounts_service = accounts_service_present();
    let summary = users_summary(&current_user, &human_users);
    Ok(UsersState {
        backend,
        current_user,
        current_uid,
        human_users,
        accounts_service,
        summary,
    })
}

/// Attempt interactive `passwd` (honest fail without TTY/display).
pub fn request_password_change() -> Result<String, HostError> {
    if which("passwd").is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "passwd 不可用，无法修改密码",
            "passwd unavailable — cannot change password",
        )));
    }
    if std::env::var_os("DISPLAY").is_none()
        && std::env::var_os("WAYLAND_DISPLAY").is_none()
        && !std::io::stdin().is_terminal()
    {
        return Err(HostError::new(crate::i18n::tr(
            "无交互终端/显示会话，无法运行 passwd（请在桌面终端执行 passwd）",
            "No interactive TTY/display session — run passwd in a desktop terminal",
        )));
    }
    let (code, _o, e) = run_cmd_loose("passwd", &[])?;
    if code == 0 {
        Ok(crate::i18n::tr("密码已更新", "Password updated"))
    } else {
        Err(HostError::new(if e.trim().is_empty() {
            crate::i18n::tr(
                &format!("passwd 退出码 {code}（需交互终端）"),
                &format!("passwd exit code {code} (needs interactive TTY)"),
            )
        } else {
            e
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_filter_humans() {
        let root = parse_passwd_line("root:x:0:0:root:/root:/bin/bash").unwrap();
        let user = parse_passwd_line("kent:x:1000:1000:Kent Lee:/home/kent:/bin/bash").unwrap();
        let nologin =
            parse_passwd_line("sync:x:4:65534:sync:/bin:/usr/sbin/nologin").unwrap();
        let nobody =
            parse_passwd_line("nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin")
                .unwrap();
        let humans = filter_human_users(&[root, user, nologin, nobody]);
        assert_eq!(humans.len(), 1);
        assert_eq!(humans[0].name, "kent");
        assert_eq!(humans[0].uid, 1000);
        assert!(users_summary("kent", &humans).contains("kent"));
    }
}
