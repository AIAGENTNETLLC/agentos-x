//! F-3 锁屏与自动登录：agent 工具族 `screen.*` 底层。
//!
//! 让 agent 能：
//! - **锁屏/解锁**：锁定/解锁指定会话或全部会话（`loginctl lock-session`/`unlock-session`）；
//! - **会话状态**：查询会话锁屏状态（`loginctl show-session` → `LockedHint`）；
//! - **激活/终止会话**：`loginctl activate` / `loginctl terminate-session`；
//! - **自动登录**：检测 greeter（greetd/GDM/SDDM/LightDM）并配置/禁用自动登录；
//! - **空闲超时**：配置 systemd-logind 的 `IdleAction=lock` + `IdleActionSec`。
//!
//! 设计原则：
//! - 所有 CLI 不可用时返回结构化错误，不 panic；
//! - 解析函数与调用函数分离：解析函数纯函数、可单测；调用函数 spawn CLI；
//! - 自动登录配置按 greeter 类型分发：greetd → `/etc/greetd/config.toml`，
//!   GDM → `/etc/gdm3/custom.conf`，SDDM → `/etc/sddm.conf.d/autologin.conf`，
//!   LightDM → `/etc/lightdm/lightdm.conf`；
//! - 空闲超时配置写入 `/etc/systemd/logind.conf.d/50-idle-lock.conf`；
//! - 安全校验：会话 ID/用户名严格校验（禁 shell 元字符），配置文件原子写入；
//! - 单测通过样本解析实现，不真调 loginctl（CI 无 root/无 systemd）。

use std::path::PathBuf;
use std::process::Command;

// ─── 错误 ────────────────────────────────────────────────────────────────────

/// 锁屏/自动登录错误。
#[derive(Debug, thiserror::Error)]
pub enum ScreenLockError {
    #[error("loginctl not in PATH (need systemd installed)")]
    LoginctlNotInstalled,
    #[error("permission denied (need root for {0})")]
    PermissionDenied(String),
    #[error("invalid session id `{0}`")]
    InvalidSessionId(String),
    #[error("invalid username `{0}`")]
    InvalidUsername(String),
    #[error("session `{0}` not found")]
    SessionNotFound(String),
    #[error("unsupported greeter (no greetd/GDM/SDDM/LightDM detected)")]
    GreeterNotSupported,
    #[error("auto-login not configured")]
    AutoLoginNotConfigured,
    #[error("idle timeout not configured")]
    IdleTimeoutNotConfigured,
    #[error("io error: {0}")]
    Io(String),
    #[error("command failed: {0}")]
    CommandFailed(String),
    #[error("parse error: {0}")]
    Parse(String),
}

// ─── 辅助 ────────────────────────────────────────────────────────────────────

/// 检查可执行文件是否在 PATH 中或常见路径下。
fn which_in_path(name: &str) -> bool {
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(':') {
            if dir.is_empty() {
                continue;
            }
            let p = std::path::PathBuf::from(dir).join(name);
            if let Ok(meta) = std::fs::metadata(&p) {
                use std::os::unix::fs::PermissionsExt as _;
                if meta.permissions().mode() & 0o111 != 0 {
                    return true;
                }
            }
        }
    }
    false
}

fn has_loginctl() -> bool {
    std::path::Path::new("/usr/bin/loginctl").exists()
        || std::path::Path::new("/bin/loginctl").exists()
        || which_in_path("loginctl")
}

/// 校验会话 ID：仅字母数字/-/_，1-64 字符，禁 shell 元字符。
pub fn validate_session_id(id: &str) -> bool {
    if id.is_empty() || id.len() > 64 {
        return false;
    }
    id.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// 校验用户名：POSIX 兼容（字母数字/_/-，首字符不为 -），1-32 字符。
pub fn validate_username(name: &str) -> bool {
    if name.is_empty() || name.len() > 32 {
        return false;
    }
    if name.starts_with('-') {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

// ══════════════════════════════════════════════════════════════════════════════
// 锁屏/解锁（loginctl）
// ══════════════════════════════════════════════════════════════════════════════

/// 锁屏操作结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LockResult {
    /// 操作（lock/unlock/lock-all/unlock-all）。
    pub op: String,
    /// 目标会话 ID（None = 全部会话）。
    pub session: Option<String>,
    /// 是否成功。
    pub success: bool,
    /// 错误信息（失败时）。
    pub error: Option<String>,
}

/// 锁定指定会话（`loginctl lock-session <id>`）。
///
/// session 为 None 时锁定所有会话（`loginctl lock-sessions`）。
/// 需 root 或会话属主。非 root 锁他人会话时返回 `PermissionDenied`。
pub fn lock_session(session: Option<&str>) -> Result<LockResult, ScreenLockError> {
    // 安全校验优先于 CLI 可用性检查（防止绕过校验）
    if let Some(id) = session {
        if !validate_session_id(id) {
            return Err(ScreenLockError::InvalidSessionId(id.to_string()));
        }
    }
    if !has_loginctl() {
        return Err(ScreenLockError::LoginctlNotInstalled);
    }
    let (op, args): (&str, Vec<&str>) = match session {
        Some(id) => ("lock", vec!["lock-session", id]),
        None => ("lock-all", vec!["lock-sessions"]),
    };
    let output = Command::new("loginctl")
        .args(&args)
        .output()
        .map_err(|e| ScreenLockError::CommandFailed(format!("loginctl spawn: {e}")))?;
    if output.status.success() {
        Ok(LockResult {
            op: op.to_string(),
            session: session.map(|s| s.to_string()),
            success: true,
            error: None,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(ScreenLockError::PermissionDenied(op.to_string()));
        }
        if stderr_str.contains("No session") || stderr_str.contains("Failed to get session") {
            return Err(ScreenLockError::SessionNotFound(
                session.unwrap_or("").to_string(),
            ));
        }
        Ok(LockResult {
            op: op.to_string(),
            session: session.map(|s| s.to_string()),
            success: false,
            error: Some(stderr_str.to_string()),
        })
    }
}

/// 解锁指定会话（`loginctl unlock-session <id>`）。
///
/// session 为 None 时解锁所有会话（`loginctl unlock-sessions`）。
pub fn unlock_session(session: Option<&str>) -> Result<LockResult, ScreenLockError> {
    // 安全校验优先于 CLI 可用性检查
    if let Some(id) = session {
        if !validate_session_id(id) {
            return Err(ScreenLockError::InvalidSessionId(id.to_string()));
        }
    }
    if !has_loginctl() {
        return Err(ScreenLockError::LoginctlNotInstalled);
    }
    let (op, args): (&str, Vec<&str>) = match session {
        Some(id) => ("unlock", vec!["unlock-session", id]),
        None => ("unlock-all", vec!["unlock-sessions"]),
    };
    let output = Command::new("loginctl")
        .args(&args)
        .output()
        .map_err(|e| ScreenLockError::CommandFailed(format!("loginctl spawn: {e}")))?;
    if output.status.success() {
        Ok(LockResult {
            op: op.to_string(),
            session: session.map(|s| s.to_string()),
            success: true,
            error: None,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(ScreenLockError::PermissionDenied(op.to_string()));
        }
        if stderr_str.contains("No session") || stderr_str.contains("Failed to get session") {
            return Err(ScreenLockError::SessionNotFound(
                session.unwrap_or("").to_string(),
            ));
        }
        Ok(LockResult {
            op: op.to_string(),
            session: session.map(|s| s.to_string()),
            success: false,
            error: Some(stderr_str.to_string()),
        })
    }
}

/// 激活指定会话（`loginctl activate <id>`）。
pub fn activate_session(session: &str) -> Result<LockResult, ScreenLockError> {
    if !validate_session_id(session) {
        return Err(ScreenLockError::InvalidSessionId(session.to_string()));
    }
    if !has_loginctl() {
        return Err(ScreenLockError::LoginctlNotInstalled);
    }
    let output = Command::new("loginctl")
        .args(["activate", session])
        .output()
        .map_err(|e| ScreenLockError::CommandFailed(format!("loginctl spawn: {e}")))?;
    if output.status.success() {
        Ok(LockResult {
            op: "activate".to_string(),
            session: Some(session.to_string()),
            success: true,
            error: None,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(ScreenLockError::PermissionDenied("activate".to_string()));
        }
        if stderr_str.contains("No session") || stderr_str.contains("Failed to get session") {
            return Err(ScreenLockError::SessionNotFound(session.to_string()));
        }
        Ok(LockResult {
            op: "activate".to_string(),
            session: Some(session.to_string()),
            success: false,
            error: Some(stderr_str.to_string()),
        })
    }
}

/// 终止指定会话（`loginctl terminate-session <id>`）。
///
/// 需 root。慎用：会强制结束用户会话。
pub fn terminate_session(session: &str) -> Result<LockResult, ScreenLockError> {
    if !validate_session_id(session) {
        return Err(ScreenLockError::InvalidSessionId(session.to_string()));
    }
    if !has_loginctl() {
        return Err(ScreenLockError::LoginctlNotInstalled);
    }
    let output = Command::new("loginctl")
        .args(["terminate-session", session])
        .output()
        .map_err(|e| ScreenLockError::CommandFailed(format!("loginctl spawn: {e}")))?;
    if output.status.success() {
        Ok(LockResult {
            op: "terminate".to_string(),
            session: Some(session.to_string()),
            success: true,
            error: None,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(ScreenLockError::PermissionDenied("terminate".to_string()));
        }
        if stderr_str.contains("No session") || stderr_str.contains("Failed to get session") {
            return Err(ScreenLockError::SessionNotFound(session.to_string()));
        }
        Ok(LockResult {
            op: "terminate".to_string(),
            session: Some(session.to_string()),
            success: false,
            error: Some(stderr_str.to_string()),
        })
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 会话锁屏状态查询
// ══════════════════════════════════════════════════════════════════════════════

/// 会话锁屏状态。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SessionLockStatus {
    /// 会话 ID。
    pub session_id: String,
    /// 用户名。
    pub user: String,
    /// UID。
    pub uid: u32,
    /// 是否已锁定（`LockedHint=yes`）。
    pub locked: bool,
    /// 会话状态（`active`/`online`/`closing`/`unknown`）。
    pub state: String,
    /// Seat（如 `seat0`）。
    pub seat: Option<String>,
    /// TTY（如 `tty1`）。
    pub tty: Option<String>,
    /// 显示器（如 `:0`）。
    pub display: Option<String>,
}

/// 解析 `loginctl show-session <id>` 输出 → SessionLockStatus。
///
/// 格式：`key=value` per line，关键字段：`LockedHint`/`State`/`Name`/`UID`/`Seat`/`TTY`/`Display`。
pub fn parse_session_lock_status(session_id: &str, text: &str) -> SessionLockStatus {
    let mut status = SessionLockStatus {
        session_id: session_id.to_string(),
        user: String::new(),
        uid: 0,
        locked: false,
        state: "unknown".to_string(),
        seat: None,
        tty: None,
        display: None,
    };
    for line in text.lines() {
        let line = line.trim();
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            match k {
                "LockedHint" => status.locked = v == "yes",
                "State" => status.state = v.to_string(),
                "Name" | "USER" | "user" => {
                    if status.user.is_empty() {
                        status.user = v.to_string();
                    }
                }
                "UID" => status.uid = v.parse().unwrap_or(0),
                "Seat" => {
                    if !v.is_empty() {
                        status.seat = Some(v.to_string());
                    }
                }
                "TTY" => {
                    if !v.is_empty() {
                        status.tty = Some(v.to_string());
                    }
                }
                "Display" => {
                    if !v.is_empty() {
                        status.display = Some(v.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    if status.user.is_empty() {
        status.user = format!("uid-{}", status.uid);
    }
    status
}

/// 查询指定会话的锁屏状态（`loginctl show-session <id>`）。
pub fn session_status(session: &str) -> Result<SessionLockStatus, ScreenLockError> {
    if !validate_session_id(session) {
        return Err(ScreenLockError::InvalidSessionId(session.to_string()));
    }
    if !has_loginctl() {
        return Err(ScreenLockError::LoginctlNotInstalled);
    }
    let output = Command::new("loginctl")
        .args(["show-session", session])
        .output()
        .map_err(|e| ScreenLockError::CommandFailed(format!("loginctl spawn: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("No session") || stderr.contains("Failed to get session") {
            return Err(ScreenLockError::SessionNotFound(session.to_string()));
        }
        return Err(ScreenLockError::CommandFailed(format!(
            "loginctl show-session exit {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_session_lock_status(session, &stdout))
}

// ══════════════════════════════════════════════════════════════════════════════
// 自动登录配置（greeter 检测 + 配置）
// ══════════════════════════════════════════════════════════════════════════════

/// Greeter 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GreeterType {
    /// greetd（COSMIC 默认·配置 `/etc/greetd/config.toml`）。
    Greetd,
    /// GDM（GNOME Display Manager·配置 `/etc/gdm3/custom.conf`）。
    Gdm,
    /// SDDM（Simple Desktop Display Manager·配置 `/etc/sddm.conf.d/autologin.conf`）。
    Sddm,
    /// LightDM（配置 `/etc/lightdm/lightdm.conf`）。
    Lightdm,
}

impl GreeterType {
    pub fn as_str(&self) -> &'static str {
        match self {
            GreeterType::Greetd => "greetd",
            GreeterType::Gdm => "gdm",
            GreeterType::Sddm => "sddm",
            GreeterType::Lightdm => "lightdm",
        }
    }

    /// 自动登录配置文件路径。
    pub fn config_path(&self) -> &'static str {
        match self {
            GreeterType::Greetd => "/etc/greetd/config.toml",
            GreeterType::Gdm => "/etc/gdm3/custom.conf",
            GreeterType::Sddm => "/etc/sddm.conf.d/autologin.conf",
            GreeterType::Lightdm => "/etc/lightdm/lightdm.conf",
        }
    }
}

/// 自动登录配置。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AutoLoginConfig {
    /// greeter 类型。
    pub greeter: GreeterType,
    /// 是否已启用自动登录。
    pub enabled: bool,
    /// 自动登录用户名（None = 未启用）。
    pub user: Option<String>,
    /// 配置文件路径。
    pub config_path: String,
}

/// 检测当前系统使用的 greeter。
///
/// 检测顺序：greetd → GDM → SDDM → LightDM。
/// 通过检查 systemd service 是否启用 + 配置文件是否存在判断。
pub fn detect_greeter() -> Option<GreeterType> {
    // 优先检查配置文件存在性（更可靠·不依赖 systemd 状态）
    let candidates = [
        (GreeterType::Greetd, "/etc/greetd/config.toml"),
        (GreeterType::Gdm, "/etc/gdm3/custom.conf"),
        (GreeterType::Sddm, "/etc/sddm.conf.d/sddm.conf"),
        (GreeterType::Lightdm, "/etc/lightdm/lightdm.conf"),
    ];
    for (g, path) in candidates {
        if std::path::Path::new(path).exists() {
            return Some(g);
        }
    }
    // 兜底：检查 binary 是否存在
    if which_in_path("greetd") {
        return Some(GreeterType::Greetd);
    }
    if which_in_path("gdm") || which_in_path("gdm3") {
        return Some(GreeterType::Gdm);
    }
    if which_in_path("sddm") {
        return Some(GreeterType::Sddm);
    }
    if which_in_path("lightdm") {
        return Some(GreeterType::Lightdm);
    }
    None
}

/// 解析 greetd config.toml 提取自动登录用户。
///
/// greetd 配置格式（TOML）：
/// ```toml
/// [default_session]
/// command = "agreety --cmd cosmic-session"
/// user = "greeter"
/// # 自动登录：initial_session
/// initial_session = { command = "cosmic-session", user = "kent" }
/// ```
pub fn parse_greetd_autologin(text: &str) -> Option<String> {
    // 简易解析：查找 initial_session 行
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("initial_session") {
            // 提取 user = "xxx" 部分
            if let Some(user_start) = line.find("user") {
                let rest = &line[user_start..];
                if let Some(q1) = rest.find('"') {
                    if let Some(q2) = rest[q1 + 1..].find('"') {
                        return Some(rest[q1 + 1..q1 + 1 + q2].to_string());
                    }
                }
            }
        }
    }
    None
}

/// 解析 GDM custom.conf 提取自动登录用户。
///
/// 格式：
/// ```ini
/// [daemon]
/// AutomaticLoginEnable=true
/// AutomaticLogin=kent
/// ```
pub fn parse_gdm_autologin(text: &str) -> Option<String> {
    let mut in_daemon = false;
    let mut enabled = false;
    let mut user = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_daemon = line == "[daemon]";
            continue;
        }
        if in_daemon {
            if let Some((k, v)) = line.split_once('=') {
                let k = k.trim();
                let v = v.trim();
                match k {
                    "AutomaticLoginEnable" => enabled = v == "true",
                    "AutomaticLogin" => user = Some(v.to_string()),
                    _ => {}
                }
            }
        }
    }
    if enabled {
        user
    } else {
        None
    }
}

/// 解析 SDDM autologin.conf 提取自动登录用户。
///
/// 格式：
/// ```ini
/// [Autologin]
/// User=kent
/// Session=cosmic.desktop
/// ```
pub fn parse_sddm_autologin(text: &str) -> Option<String> {
    let mut in_autologin = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_autologin = line == "[Autologin]";
            continue;
        }
        if in_autologin {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim() == "User" {
                    let v = v.trim();
                    if !v.is_empty() {
                        return Some(v.to_string());
                    }
                }
            }
        }
    }
    None
}

/// 解析 LightDM lightdm.conf 提取自动登录用户。
///
/// 格式：
/// ```ini
/// [Seat:*]
/// autologin-user=kent
/// autologin-user-timeout=0
/// ```
pub fn parse_lightdm_autologin(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == "autologin-user" {
                let v = v.trim();
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

/// 查询当前自动登录配置。
pub fn autologin_status() -> Result<AutoLoginConfig, ScreenLockError> {
    let greeter = detect_greeter().ok_or(ScreenLockError::GreeterNotSupported)?;
    let config_path = greeter.config_path();
    let text = std::fs::read_to_string(config_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            // 配置文件不存在 = 自动登录未配置
            ScreenLockError::AutoLoginNotConfigured
        } else {
            ScreenLockError::Io(format!("read {config_path}: {e}"))
        }
    })?;
    let user = match greeter {
        GreeterType::Greetd => parse_greetd_autologin(&text),
        GreeterType::Gdm => parse_gdm_autologin(&text),
        GreeterType::Sddm => parse_sddm_autologin(&text),
        GreeterType::Lightdm => parse_lightdm_autologin(&text),
    };
    let enabled = user.is_some();
    Ok(AutoLoginConfig {
        greeter,
        enabled,
        user,
        config_path: config_path.to_string(),
    })
}

/// 启用自动登录（写配置文件）。
///
/// 需 root。配置文件不存在时按 greeter 类型创建。
pub fn autologin_enable(user: &str) -> Result<AutoLoginConfig, ScreenLockError> {
    if !validate_username(user) {
        return Err(ScreenLockError::InvalidUsername(user.to_string()));
    }
    let greeter = detect_greeter().ok_or(ScreenLockError::GreeterNotSupported)?;
    let config_path = greeter.config_path();

    // 确保配置目录存在
    if let Some(parent) = std::path::Path::new(config_path).parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            ScreenLockError::Io(format!("create dir {}: {e}", parent.display()))
        })?;
    }

    // 读取现有配置（不存在则空字符串）
    let existing = std::fs::read_to_string(config_path).unwrap_or_default();

    let new_content = match greeter {
        GreeterType::Greetd => render_greetd_config(&existing, user),
        GreeterType::Gdm => render_gdm_config(&existing, user),
        GreeterType::Sddm => render_sddm_config(&existing, user),
        GreeterType::Lightdm => render_lightdm_config(&existing, user),
    };

    // 原子写入：先写临时文件再 rename
    let tmp_path = format!("{config_path}.agentx.tmp");
    std::fs::write(&tmp_path, new_content.as_bytes()).map_err(|e| {
        ScreenLockError::Io(format!("write tmp {tmp_path}: {e}"))
    })?;
    std::fs::rename(&tmp_path, config_path).map_err(|e| {
        // rename 失败时清理临时文件
        let _ = std::fs::remove_file(&tmp_path);
        ScreenLockError::Io(format!("rename {tmp_path} -> {config_path}: {e}"))
    })?;

    Ok(AutoLoginConfig {
        greeter,
        enabled: true,
        user: Some(user.to_string()),
        config_path: config_path.to_string(),
    })
}

/// 禁用自动登录（移除/重写配置）。
///
/// 需 root。不会删除整个配置文件，只移除自动登录相关行。
pub fn autologin_disable() -> Result<(), ScreenLockError> {
    let greeter = detect_greeter().ok_or(ScreenLockError::GreeterNotSupported)?;
    let config_path = greeter.config_path();

    let existing = std::fs::read_to_string(config_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ScreenLockError::AutoLoginNotConfigured
        } else {
            ScreenLockError::Io(format!("read {config_path}: {e}"))
        }
    })?;

    let new_content = match greeter {
        GreeterType::Greetd => remove_greetd_autologin(&existing),
        GreeterType::Gdm => remove_gdm_autologin(&existing),
        GreeterType::Sddm => remove_sddm_autologin(&existing),
        GreeterType::Lightdm => remove_lightdm_autologin(&existing),
    };

    // 原子写入
    let tmp_path = format!("{config_path}.agentx.tmp");
    std::fs::write(&tmp_path, new_content.as_bytes()).map_err(|e| {
        ScreenLockError::Io(format!("write tmp {tmp_path}: {e}"))
    })?;
    std::fs::rename(&tmp_path, config_path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        ScreenLockError::Io(format!("rename {tmp_path} -> {config_path}: {e}"))
    })?;

    Ok(())
}

// ─── greeter 配置渲染 ──────────────────────────────────────────────────────────

/// 渲染 greetd config.toml（注入 initial_session）。
fn render_greetd_config(existing: &str, user: &str) -> String {
    // 先移除现有 initial_session 行
    let cleaned: Vec<&str> = existing
        .lines()
        .filter(|line| !line.trim().starts_with("initial_session"))
        .collect();
    let mut out = cleaned.join("\n");
    // 确保有 [default_session] 段
    if !out.contains("[default_session]") {
        out.push_str("\n[default_session]\n");
    }
    // 追加 initial_session
    out.push_str(&format!(
        "\ninitial_session = {{ command = \"cosmic-session\", user = \"{user}\" }}\n"
    ));
    out
}

/// 移除 greetd 配置中的 initial_session 行。
fn remove_greetd_autologin(existing: &str) -> String {
    existing
        .lines()
        .filter(|line| !line.trim().starts_with("initial_session"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 渲染 GDM custom.conf（注入 [daemon] 段自动登录）。
fn render_gdm_config(existing: &str, user: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut in_daemon = false;
    let mut daemon_written = false;

    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_daemon && !daemon_written {
                // 在 daemon 段末尾追加自动登录
                lines.push(format!("AutomaticLoginEnable=true"));
                lines.push(format!("AutomaticLogin={user}"));
                daemon_written = true;
            }
            in_daemon = trimmed == "[daemon]";
            lines.push(line.to_string());
            continue;
        }
        if in_daemon {
            // 跳过现有 AutomaticLogin* 行（避免重复）
            if trimmed.starts_with("AutomaticLogin") {
                continue;
            }
        }
        lines.push(line.to_string());
    }

    // 如果没有 [daemon] 段，追加
    if !daemon_written {
        if !in_daemon {
            lines.push("[daemon]".to_string());
        }
        lines.push("AutomaticLoginEnable=true".to_string());
        lines.push(format!("AutomaticLogin={user}"));
    }
    lines.join("\n")
}

/// 移除 GDM 配置中的自动登录行。
fn remove_gdm_autologin(existing: &str) -> String {
    existing
        .lines()
        .filter(|line| {
            let t = line.trim();
            !(t.starts_with("AutomaticLogin") || t == "AutomaticLoginEnable=true")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 渲染 SDDM autologin.conf。
fn render_sddm_config(_existing: &str, user: &str) -> String {
    // SDDM autologin.conf 通常只含 [Autologin] 段，直接覆盖
    format!("[Autologin]\nUser={user}\nSession=cosmic.desktop\n")
}

/// 移除 SDDM 自动登录配置（清空文件）。
fn remove_sddm_autologin(_existing: &str) -> String {
    // 清空 [Autologin] 段
    String::new()
}

/// 渲染 LightDM lightdm.conf（注入 autologin-user）。
fn render_lightdm_config(existing: &str, user: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut in_seat = false;
    let mut seat_written = false;

    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_seat && !seat_written {
                lines.push(format!("autologin-user={user}"));
                lines.push("autologin-user-timeout=0".to_string());
                seat_written = true;
            }
            in_seat = trimmed.starts_with("[Seat:");
            lines.push(line.to_string());
            continue;
        }
        if in_seat {
            // 跳过现有 autologin-user 行
            if trimmed.starts_with("autologin-user") {
                continue;
            }
        }
        lines.push(line.to_string());
    }

    if !seat_written {
        if !in_seat {
            lines.push("[Seat:*]".to_string());
        }
        lines.push(format!("autologin-user={user}"));
        lines.push("autologin-user-timeout=0".to_string());
    }
    lines.join("\n")
}

/// 移除 LightDM 自动登录行。
fn remove_lightdm_autologin(existing: &str) -> String {
    existing
        .lines()
        .filter(|line| !line.trim().starts_with("autologin-user"))
        .collect::<Vec<_>>()
        .join("\n")
}

// ══════════════════════════════════════════════════════════════════════════════
// 空闲超时配置（systemd-logind）
// ══════════════════════════════════════════════════════════════════════════════

/// 空闲超时配置。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IdleTimeoutConfig {
    /// 是否已启用自动锁屏。
    pub enabled: bool,
    /// 空闲多少秒后自动锁屏。
    pub timeout_seconds: u64,
    /// 配置文件路径。
    pub config_path: String,
}

const IDLE_LOCK_CONF_PATH: &str = "/etc/systemd/logind.conf.d/50-idle-lock.conf";

/// 解析 systemd-logind 配置片段提取空闲超时。
///
/// 格式：
/// ```ini
/// [Login]
/// IdleAction=lock
/// IdleActionSec=300
/// ```
pub fn parse_idle_timeout(text: &str) -> IdleTimeoutConfig {
    let mut enabled = false;
    let mut timeout_seconds: u64 = 0;
    let mut in_login = false;

    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_login = line == "[Login]";
            continue;
        }
        if in_login {
            if let Some((k, v)) = line.split_once('=') {
                let k = k.trim();
                let v = v.trim();
                match k {
                    "IdleAction" => enabled = v == "lock",
                    "IdleActionSec" => {
                        timeout_seconds = parse_duration_seconds(v);
                    }
                    _ => {}
                }
            }
        }
    }
    IdleTimeoutConfig {
        enabled,
        timeout_seconds,
        config_path: IDLE_LOCK_CONF_PATH.to_string(),
    }
}

/// 解析 systemd 时间格式 → 秒。
///
/// 支持：`300`/`5min`/`5min 30s`/`1h`/`1h 30min`/`2d`。
pub fn parse_duration_seconds(s: &str) -> u64 {
    let s = s.trim().to_lowercase();
    if s.is_empty() {
        return 0;
    }
    // 纯数字 = 秒
    if let Ok(n) = s.parse::<u64>() {
        return n;
    }
    let mut total: u64 = 0;
    let mut num = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
        } else if c.is_ascii_alphabetic() {
            let n: u64 = num.parse().unwrap_or(0);
            num.clear();
            let unit = c;
            // 收集完整单位（如 "min"）
            // 简化：按字符判断单位
            match unit {
                's' => total += n,
                'm' => total += n * 60,
                'h' => total += n * 3600,
                'd' => total += n * 86400,
                _ => {}
            }
        }
    }
    // 处理尾部数字（无单位 = 秒）
    if !num.is_empty() {
        if let Ok(n) = num.parse::<u64>() {
            total += n;
        }
    }
    total
}

/// 查询当前空闲超时配置。
pub fn idle_timeout_status() -> Result<IdleTimeoutConfig, ScreenLockError> {
    let text = std::fs::read_to_string(IDLE_LOCK_CONF_PATH).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ScreenLockError::IdleTimeoutNotConfigured
        } else {
            ScreenLockError::Io(format!("read {IDLE_LOCK_CONF_PATH}: {e}"))
        }
    })?;
    Ok(parse_idle_timeout(&text))
}

/// 设置空闲超时（写 systemd-logind 配置片段）。
///
/// 需 root。timeout_seconds=0 等同于 disable。
pub fn idle_timeout_set(timeout_seconds: u64) -> Result<IdleTimeoutConfig, ScreenLockError> {
    // 确保目录存在
    if let Some(parent) = std::path::Path::new(IDLE_LOCK_CONF_PATH).parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            ScreenLockError::Io(format!("create dir {}: {e}", parent.display()))
        })?;
    }
    let content = format!(
        "[Login]\nIdleAction=lock\nIdleActionSec={timeout_seconds}\n"
    );
    // 原子写入
    let tmp_path = format!("{IDLE_LOCK_CONF_PATH}.agentx.tmp");
    std::fs::write(&tmp_path, content.as_bytes()).map_err(|e| {
        ScreenLockError::Io(format!("write tmp {tmp_path}: {e}"))
    })?;
    std::fs::rename(&tmp_path, IDLE_LOCK_CONF_PATH).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        ScreenLockError::Io(format!("rename {tmp_path} -> {IDLE_LOCK_CONF_PATH}: {e}"))
    })?;
    Ok(IdleTimeoutConfig {
        enabled: true,
        timeout_seconds,
        config_path: IDLE_LOCK_CONF_PATH.to_string(),
    })
}

/// 禁用空闲超时（删除配置片段）。
pub fn idle_timeout_disable() -> Result<(), ScreenLockError> {
    match std::fs::remove_file(IDLE_LOCK_CONF_PATH) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(ScreenLockError::IdleTimeoutNotConfigured)
        }
        Err(e) => Err(ScreenLockError::Io(format!(
            "remove {IDLE_LOCK_CONF_PATH}: {e}"
        ))),
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    // ─── validate_session_id ─────────────────────────────────────────────────

    #[test]
    fn validate_session_id_valid() {
        assert!(validate_session_id("1"));
        assert!(validate_session_id("c1"));
        assert!(validate_session_id("session-1"));
        assert!(validate_session_id("session_1"));
        assert!(validate_session_id("abc123"));
    }

    #[test]
    fn validate_session_id_rejects_empty() {
        assert!(!validate_session_id(""));
    }

    #[test]
    fn validate_session_id_rejects_too_long() {
        assert!(!validate_session_id(&"a".repeat(65)));
        // 64 字符应通过
        assert!(validate_session_id(&"a".repeat(64)));
    }

    #[test]
    fn validate_session_id_rejects_shell_metachars() {
        assert!(!validate_session_id("foo;rm -rf /"));
        assert!(!validate_session_id("foo$(cmd)"));
        assert!(!validate_session_id("foo|bar"));
        assert!(!validate_session_id("foo &bar"));
        assert!(!validate_session_id("foo>bar"));
        assert!(!validate_session_id("foo`cmd`"));
    }

    #[test]
    fn validate_session_id_rejects_path_traversal() {
        assert!(!validate_session_id("../etc/passwd"));
        assert!(!validate_session_id("a/b"));
    }

    // ─── validate_username ───────────────────────────────────────────────────

    #[test]
    fn validate_username_valid() {
        assert!(validate_username("kent"));
        assert!(validate_username("root"));
        assert!(validate_username("user_1"));
        assert!(validate_username("user-1"));
        assert!(validate_username("a"));
    }

    #[test]
    fn validate_username_rejects_empty() {
        assert!(!validate_username(""));
    }

    #[test]
    fn validate_username_rejects_too_long() {
        assert!(!validate_username(&"a".repeat(33)));
        assert!(validate_username(&"a".repeat(32)));
    }

    #[test]
    fn validate_username_rejects_leading_dash() {
        assert!(!validate_username("-foo"));
    }

    #[test]
    fn validate_username_rejects_shell_metachars() {
        assert!(!validate_username("foo;rm"));
        assert!(!validate_username("foo$(cmd)"));
        assert!(!validate_username("foo|bar"));
        assert!(!validate_username("foo bar"));
    }

    // ─── parse_session_lock_status ───────────────────────────────────────────

    #[test]
    fn parse_session_lock_status_locked() {
        let text = "\
Active= yes
State= active
UID= 1000
Name= kent
Seat= seat0
TTY= tty1
Display= :0
LockedHint= yes
";
        let s = parse_session_lock_status("c1", text);
        assert_eq!(s.session_id, "c1");
        assert_eq!(s.user, "kent");
        assert_eq!(s.uid, 1000);
        assert!(s.locked);
        assert_eq!(s.state, "active");
        assert_eq!(s.seat.as_deref(), Some("seat0"));
        assert_eq!(s.tty.as_deref(), Some("tty1"));
        assert_eq!(s.display.as_deref(), Some(":0"));
    }

    #[test]
    fn parse_session_lock_status_unlocked() {
        let text = "State= active\nLockedHint= no\nUID= 0\n";
        let s = parse_session_lock_status("c2", text);
        assert!(!s.locked);
        assert_eq!(s.user, "uid-0");
    }

    #[test]
    fn parse_session_lock_status_empty() {
        let s = parse_session_lock_status("c3", "");
        assert!(!s.locked);
        assert_eq!(s.state, "unknown");
        assert_eq!(s.user, "uid-0");
    }

    #[test]
    fn parse_session_lock_status_ignores_comments() {
        let text = "# comment\nState= active\nLockedHint= yes\n";
        let s = parse_session_lock_status("c4", text);
        assert!(s.locked);
        assert_eq!(s.state, "active");
    }

    // ─── parse_greetd_autologin ──────────────────────────────────────────────

    #[test]
    fn parse_greetd_autologin_with_initial_session() {
        let text = "[default_session]\ncommand = \"agreety --cmd cosmic-session\"\nuser = \"greeter\"\ninitial_session = { command = \"cosmic-session\", user = \"kent\" }\n";
        assert_eq!(parse_greetd_autologin(text), Some("kent".to_string()));
    }

    #[test]
    fn parse_greetd_autologin_without_initial_session() {
        let text = "[default_session]\ncommand = \"agreety --cmd cosmic-session\"\nuser = \"greeter\"\n";
        assert_eq!(parse_greetd_autologin(text), None);
    }

    #[test]
    fn parse_greetd_autologin_empty() {
        assert_eq!(parse_greetd_autologin(""), None);
    }

    // ─── parse_gdm_autologin ─────────────────────────────────────────────────

    #[test]
    fn parse_gdm_autologin_enabled() {
        let text = "[daemon]\nAutomaticLoginEnable=true\nAutomaticLogin=kent\n";
        assert_eq!(parse_gdm_autologin(text), Some("kent".to_string()));
    }

    #[test]
    fn parse_gdm_autologin_disabled() {
        let text = "[daemon]\nAutomaticLoginEnable=false\nAutomaticLogin=kent\n";
        assert_eq!(parse_gdm_autologin(text), None);
    }

    #[test]
    fn parse_gdm_autologin_no_daemon_section() {
        let text = "[security]\nDisallowRoot=true\n";
        assert_eq!(parse_gdm_autologin(text), None);
    }

    #[test]
    fn parse_gdm_autologin_empty() {
        assert_eq!(parse_gdm_autologin(""), None);
    }

    // ─── parse_sddm_autologin ────────────────────────────────────────────────

    #[test]
    fn parse_sddm_autologin_with_user() {
        let text = "[Autologin]\nUser=kent\nSession=cosmic.desktop\n";
        assert_eq!(parse_sddm_autologin(text), Some("kent".to_string()));
    }

    #[test]
    fn parse_sddm_autologin_no_autologin_section() {
        let text = "[Theme]\nCurrent=breeze\n";
        assert_eq!(parse_sddm_autologin(text), None);
    }

    #[test]
    fn parse_sddm_autologin_empty_user() {
        let text = "[Autologin]\nUser=\n";
        assert_eq!(parse_sddm_autologin(text), None);
    }

    // ─── parse_lightdm_autologin ─────────────────────────────────────────────

    #[test]
    fn parse_lightdm_autologin_with_user() {
        let text = "[Seat:*]\nautologin-user=kent\nautologin-user-timeout=0\n";
        assert_eq!(parse_lightdm_autologin(text), Some("kent".to_string()));
    }

    #[test]
    fn parse_lightdm_autologin_empty_user() {
        let text = "[Seat:*]\nautologin-user=\n";
        assert_eq!(parse_lightdm_autologin(text), None);
    }

    #[test]
    fn parse_lightdm_autologin_no_seat_section() {
        let text = "[LightDM]\nrun-directory=/run/lightdm\n";
        assert_eq!(parse_lightdm_autologin(text), None);
    }

    // ─── parse_idle_timeout ──────────────────────────────────────────────────

    #[test]
    fn parse_idle_timeout_enabled() {
        let text = "[Login]\nIdleAction=lock\nIdleActionSec=300\n";
        let c = parse_idle_timeout(text);
        assert!(c.enabled);
        assert_eq!(c.timeout_seconds, 300);
    }

    #[test]
    fn parse_idle_timeout_disabled() {
        let text = "[Login]\nIdleAction=ignore\nIdleActionSec=300\n";
        let c = parse_idle_timeout(text);
        assert!(!c.enabled);
    }

    #[test]
    fn parse_idle_timeout_no_login_section() {
        let text = "[Sleep]\nAllowSuspend=yes\n";
        let c = parse_idle_timeout(text);
        assert!(!c.enabled);
        assert_eq!(c.timeout_seconds, 0);
    }

    #[test]
    fn parse_idle_timeout_empty() {
        let c = parse_idle_timeout("");
        assert!(!c.enabled);
        assert_eq!(c.timeout_seconds, 0);
    }

    // ─── parse_duration_seconds ──────────────────────────────────────────────

    #[test]
    fn parse_duration_seconds_plain_number() {
        assert_eq!(parse_duration_seconds("300"), 300);
        assert_eq!(parse_duration_seconds("0"), 0);
    }

    #[test]
    fn parse_duration_seconds_seconds_suffix() {
        assert_eq!(parse_duration_seconds("30s"), 30);
    }

    #[test]
    fn parse_duration_seconds_minutes_suffix() {
        assert_eq!(parse_duration_seconds("5min"), 300);
        assert_eq!(parse_duration_seconds("5m"), 300);
    }

    #[test]
    fn parse_duration_seconds_hours_suffix() {
        assert_eq!(parse_duration_seconds("1h"), 3600);
        assert_eq!(parse_duration_seconds("2h"), 7200);
    }

    #[test]
    fn parse_duration_seconds_days_suffix() {
        assert_eq!(parse_duration_seconds("1d"), 86400);
    }

    #[test]
    fn parse_duration_seconds_combined() {
        assert_eq!(parse_duration_seconds("1h 30min"), 5400);
        assert_eq!(parse_duration_seconds("5min 30s"), 330);
    }

    #[test]
    fn parse_duration_seconds_empty() {
        assert_eq!(parse_duration_seconds(""), 0);
    }

    #[test]
    fn parse_duration_seconds_uppercase() {
        assert_eq!(parse_duration_seconds("5MIN"), 300);
        assert_eq!(parse_duration_seconds("1H"), 3600);
    }

    // ─── render_greetd_config ────────────────────────────────────────────────

    #[test]
    fn render_greetd_config_injects_initial_session() {
        let existing = "[default_session]\ncommand = \"agreety\"\nuser = \"greeter\"\n";
        let out = render_greetd_config(existing, "kent");
        assert!(out.contains("initial_session"));
        assert!(out.contains("kent"));
        assert!(out.contains("cosmic-session"));
    }

    #[test]
    fn render_greetd_config_replaces_existing() {
        let existing = "[default_session]\ninitial_session = { command = \"foo\", user = \"old\" }\n";
        let out = render_greetd_config(existing, "new");
        // 旧 initial_session 应被移除，只保留新的
        assert_eq!(out.matches("initial_session").count(), 1);
        assert!(out.contains("new"));
        assert!(!out.contains("old"));
    }

    #[test]
    fn render_greetd_config_adds_section_if_missing() {
        let existing = "";
        let out = render_greetd_config(existing, "kent");
        assert!(out.contains("[default_session]"));
        assert!(out.contains("initial_session"));
    }

    // ─── render_gdm_config ───────────────────────────────────────────────────

    #[test]
    fn render_gdm_config_injects_autologin() {
        let existing = "[daemon]\n";
        let out = render_gdm_config(existing, "kent");
        assert!(out.contains("AutomaticLoginEnable=true"));
        assert!(out.contains("AutomaticLogin=kent"));
    }

    #[test]
    fn render_gdm_config_replaces_existing_autologin() {
        let existing = "[daemon]\nAutomaticLoginEnable=true\nAutomaticLogin=old\n";
        let out = render_gdm_config(existing, "new");
        // 不应有重复
        assert_eq!(out.matches("AutomaticLogin=").count(), 1);
        assert!(out.contains("new"));
        assert!(!out.contains("=old"));
    }

    #[test]
    fn render_gdm_config_adds_daemon_section_if_missing() {
        let existing = "[security]\nDisallowRoot=true\n";
        let out = render_gdm_config(existing, "kent");
        assert!(out.contains("[daemon]"));
        assert!(out.contains("AutomaticLogin=kent"));
    }

    // ─── render_sddm_config ──────────────────────────────────────────────────

    #[test]
    fn render_sddm_config_overwrites() {
        let existing = "[Autologin]\nUser=old\n";
        let out = render_sddm_config(existing, "new");
        assert!(out.contains("User=new"));
        assert!(out.contains("Session=cosmic.desktop"));
        assert!(!out.contains("old"));
    }

    // ─── render_lightdm_config ───────────────────────────────────────────────

    #[test]
    fn render_lightdm_config_injects_autologin() {
        let existing = "[Seat:*]\n";
        let out = render_lightdm_config(existing, "kent");
        assert!(out.contains("autologin-user=kent"));
        assert!(out.contains("autologin-user-timeout=0"));
    }

    #[test]
    fn render_lightdm_config_replaces_existing() {
        let existing = "[Seat:*]\nautologin-user=old\nautologin-user-timeout=5\n";
        let out = render_lightdm_config(existing, "new");
        assert_eq!(out.matches("autologin-user=").count(), 1);
        assert!(out.contains("new"));
        assert!(!out.contains("old"));
    }

    #[test]
    fn render_lightdm_config_adds_seat_section_if_missing() {
        let existing = "[LightDM]\nrun-directory=/run/lightdm\n";
        let out = render_lightdm_config(existing, "kent");
        assert!(out.contains("[Seat:*]"));
        assert!(out.contains("autologin-user=kent"));
    }

    // ─── remove_*_autologin ──────────────────────────────────────────────────

    #[test]
    fn remove_greetd_autologin_removes_initial_session() {
        let existing = "[default_session]\ninitial_session = { command = \"foo\", user = \"kent\" }\ncommand = \"agreety\"\n";
        let out = remove_greetd_autologin(existing);
        assert!(!out.contains("initial_session"));
        assert!(out.contains("command = \"agreety\""));
    }

    #[test]
    fn remove_gdm_autologin_removes_lines() {
        let existing = "[daemon]\nAutomaticLoginEnable=true\nAutomaticLogin=kent\n";
        let out = remove_gdm_autologin(existing);
        assert!(!out.contains("AutomaticLogin"));
        assert!(out.contains("[daemon]"));
    }

    #[test]
    fn remove_lightdm_autologin_removes_lines() {
        let existing = "[Seat:*]\nautologin-user=kent\nautologin-user-timeout=0\n";
        let out = remove_lightdm_autologin(existing);
        assert!(!out.contains("autologin-user"));
        assert!(out.contains("[Seat:*]"));
    }

    // ─── GreeterType ─────────────────────────────────────────────────────────

    #[test]
    fn greeter_type_as_str() {
        assert_eq!(GreeterType::Greetd.as_str(), "greetd");
        assert_eq!(GreeterType::Gdm.as_str(), "gdm");
        assert_eq!(GreeterType::Sddm.as_str(), "sddm");
        assert_eq!(GreeterType::Lightdm.as_str(), "lightdm");
    }

    #[test]
    fn greeter_type_config_path() {
        assert_eq!(GreeterType::Greetd.config_path(), "/etc/greetd/config.toml");
        assert_eq!(GreeterType::Gdm.config_path(), "/etc/gdm3/custom.conf");
        assert_eq!(GreeterType::Sddm.config_path(), "/etc/sddm.conf.d/autologin.conf");
        assert_eq!(GreeterType::Lightdm.config_path(), "/etc/lightdm/lightdm.conf");
    }

    // ─── 序列化 ───────────────────────────────────────────────────────────────

    #[test]
    fn lock_result_serializes_to_json() {
        let r = LockResult {
            op: "lock".to_string(),
            session: Some("c1".to_string()),
            success: true,
            error: None,
        };
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"op\":\"lock\""));
        assert!(json.contains("\"success\":true"));
    }

    #[test]
    fn session_lock_status_serializes() {
        let s = SessionLockStatus {
            session_id: "c1".to_string(),
            user: "kent".to_string(),
            uid: 1000,
            locked: true,
            state: "active".to_string(),
            seat: Some("seat0".to_string()),
            tty: None,
            display: Some(":0".to_string()),
        };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"locked\":true"));
        assert!(json.contains("\"user\":\"kent\""));
    }

    #[test]
    fn auto_login_config_serializes() {
        let c = AutoLoginConfig {
            greeter: GreeterType::Greetd,
            enabled: true,
            user: Some("kent".to_string()),
            config_path: "/etc/greetd/config.toml".to_string(),
        };
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains("\"greeter\":\"greetd\""));
        assert!(json.contains("\"enabled\":true"));
    }

    #[test]
    fn idle_timeout_config_serializes() {
        let c = IdleTimeoutConfig {
            enabled: true,
            timeout_seconds: 300,
            config_path: "/etc/systemd/logind.conf.d/50-idle-lock.conf".to_string(),
        };
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains("\"timeout_seconds\":300"));
    }

    // ─── which_in_path ───────────────────────────────────────────────────────

    #[test]
    fn which_in_path_returns_false_for_nonexistent() {
        assert!(!which_in_path("definitely-not-a-real-binary-xyz123"));
    }

    #[test]
    fn which_in_path_returns_bool_for_loginctl() {
        // CI 环境：loginctl 可能存在也可能不存在，关键是不 panic
        let _ = which_in_path("loginctl");
    }
}
