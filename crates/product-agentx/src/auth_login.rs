//! F-2：用户登录 / PAM 管理 agent 工具底层。
//!
//! 让 agent 能：
//! - 读取/校验/渲染 PAM 服务配置（`/etc/pam.d/<service>`）；
//! - 验证用户凭据（用户名+密码，经 `pamtester` 调用 PAM 栈，密码经 stdin 不进命令行）；
//! - 列出/查询活跃登录会话（`loginctl`）；
//! - 读取 `/etc/login.defs` 登录策略（UID 范围、密码策略、umask 等）。
//!
//! 设计原则：
//! - PAM 配置以行为单位解析，保留 type/control/module/args 四元组；
//! - 凭据验证：`pamtester <service> <username> authenticate`，密码经 stdin 传入；
//!   不记录密码到日志/错误信息；exit 0 = valid，非 0 = invalid；
//! - 会话查询：`loginctl list-sessions --no-legend --plain` + `loginctl show-session <id>`；
//! - login.defs：键值解析，常见键映射到结构体字段，其余进 `extra`；
//! - 失败返回结构化错误字符串，不 panic；
//! - 单测通过样本解析实现，不真调 pamtester/loginctl（CI 无 root/PAM 栈）。

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::io::Write as _;

/// PAM/auth 操作错误。
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("pamtester not in PATH (install pamtester package)")]
    PamtesterNotInstalled,
    #[error("loginctl not in PATH (need systemd installed)")]
    LoginctlNotInstalled,
    #[error("invalid pam service name `{0}`")]
    InvalidServiceName(String),
    #[error("pam service `{0}` not found")]
    ServiceNotFound(String),
    #[error("session `{0}` not found")]
    SessionNotFound(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("command failed: {0}")]
    CommandFailed(String),
    #[error("parse error: {0}")]
    Parse(String),
}

/// PAM 配置行类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PamLineType {
    Auth,
    Account,
    Password,
    Session,
}

impl PamLineType {
    /// 从字符串解析（大小写敏感，PAM 类型为小写）。
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "auth" => Some(PamLineType::Auth),
            "account" => Some(PamLineType::Account),
            "password" => Some(PamLineType::Password),
            "session" => Some(PamLineType::Session),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            PamLineType::Auth => "auth",
            PamLineType::Account => "account",
            PamLineType::Password => "password",
            PamLineType::Session => "session",
        }
    }
}

/// PAM 控制标志（control value）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PamControl {
    Required,
    Requisite,
    Sufficient,
    Optional,
    /// `[value1=value1 value2=value2 ...]` 形式的高级控制。
    Advanced(String),
}

impl PamControl {
    /// 从 token 解析控制标志。
    pub fn from_token(tok: &str) -> Self {
        match tok {
            "required" => PamControl::Required,
            "requisite" => PamControl::Requisite,
            "sufficient" => PamControl::Sufficient,
            "optional" => PamControl::Optional,
            // 形如 [success=ok new_authtok_reqd=ok ...]
            other if other.starts_with('[') && other.ends_with(']') => {
                PamControl::Advanced(other.to_string())
            }
            _ => PamControl::Optional, // 未知 → 兜底 optional
        }
    }

    pub fn as_str(&self) -> String {
        match self {
            PamControl::Required => "required".to_string(),
            PamControl::Requisite => "requisite".to_string(),
            PamControl::Sufficient => "sufficient".to_string(),
            PamControl::Optional => "optional".to_string(),
            PamControl::Advanced(s) => s.clone(),
        }
    }
}

/// PAM 配置单行（type control module args...）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PamLine {
    pub line_type: PamLineType,
    pub control: PamControl,
    pub module: String,
    pub args: Vec<String>,
}

/// 一个 PAM 服务配置（对应 `/etc/pam.d/<service>` 文件）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PamServiceConfig {
    pub service_name: String,
    pub lines: Vec<PamLine>,
}

/// 凭据验证结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CredentialCheckResult {
    pub username: String,
    pub valid: bool,
    /// 失败原因（不含密码）。
    pub reason: Option<String>,
}

/// 登录会话快照（来自 `loginctl`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoginSession {
    pub session_id: String,
    pub uid: u32,
    pub username: String,
    pub seat: Option<String>,
    pub tty: Option<String>,
    pub remote_host: Option<String>,
    /// active / online / closing。
    pub state: String,
    /// 登录时间（UNIX 秒）。
    pub login_time: Option<u64>,
}

/// `/etc/login.defs` 策略摘要。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoginDefs {
    pub uid_min: u32,
    pub uid_max: u32,
    pub gid_min: u32,
    pub gid_max: u32,
    pub pass_min_len: u32,
    pub pass_max_days: u32,
    pub pass_min_days: u32,
    pub pass_warn_age: u32,
    pub umask: u32,
    /// 未映射到字段的其它键。
    pub extra: HashMap<String, String>,
}

impl Default for LoginDefs {
    fn default() -> Self {
        // Debian/Ubuntu 默认值。
        LoginDefs {
            uid_min: 1000,
            uid_max: 59999,
            gid_min: 1000,
            gid_max: 59999,
            pass_min_len: 5,
            pass_max_days: 99999,
            pass_min_days: 0,
            pass_warn_age: 7,
            umask: 0o022,
            extra: HashMap::new(),
        }
    }
}

// ─── PAM 服务配置读写 ────────────────────────────────────────────────────────

const PAM_D_DIR: &str = "/etc/pam.d";

/// 校验 PAM 服务名（仅字母数字-_，防路径穿越）。
pub fn is_valid_service_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// 列出 `/etc/pam.d/` 下所有 PAM 服务名。
pub fn list_pam_services() -> Result<Vec<String>, AuthError> {
    let entries = std::fs::read_dir(PAM_D_DIR)
        .map_err(|e| AuthError::Io(format!("read {}: {e}", PAM_D_DIR)))?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| AuthError::Io(format!("readdir: {e}")))?;
        let fname = entry.file_name();
        let name = fname.to_string_lossy();
        // 跳过隐藏文件（如 .config.swp）和常见备份。
        if name.starts_with('.') || name.ends_with('~') || name.ends_with(".bak") {
            continue;
        }
        if is_valid_service_name(&name) {
            names.push(name.to_string());
        }
    }
    names.sort();
    Ok(names)
}

/// 读取某 PAM 服务配置。
pub fn read_pam_service(name: &str) -> Result<PamServiceConfig, AuthError> {
    if !is_valid_service_name(name) {
        return Err(AuthError::InvalidServiceName(name.to_string()));
    }
    let path = format!("{PAM_D_DIR}/{name}");
    let content = std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AuthError::ServiceNotFound(name.to_string())
        } else {
            AuthError::Io(format!("read {path}: {e}"))
        }
    })?;
    let lines = parse_pam_config(&content);
    Ok(PamServiceConfig {
        service_name: name.to_string(),
        lines,
    })
}

/// 渲染 PAM 服务配置为文本。
pub fn render_pam_service(config: &PamServiceConfig) -> Result<String, AuthError> {
    if !is_valid_service_name(&config.service_name) {
        return Err(AuthError::InvalidServiceName(config.service_name.clone()));
    }
    let mut s = String::new();
    s.push_str(&format!("# PAM config for {}\n", config.service_name));
    for line in &config.lines {
        let mut row = String::new();
        row.push_str(line.line_type.as_str());
        row.push(' ');
        row.push_str(&line.control.as_str());
        row.push(' ');
        row.push_str(&line.module);
        for arg in &line.args {
            row.push(' ');
            row.push_str(arg);
        }
        s.push_str(&row);
        s.push('\n');
    }
    Ok(s)
}

/// 解析 PAM 配置文本 → PamLine 列表（跳过注释/空行）。
pub fn parse_pam_config(text: &str) -> Vec<PamLine> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(pl) = parse_pam_line(line) {
            out.push(pl);
        }
    }
    out
}

/// 解析单行 PAM 配置。
///
/// 格式：`<type> <control> <module> [args...]`
/// control 可能是裸 token（required/requisite/sufficient/optional）
/// 或 `[key=val key=val]` 形式（此时整体作为一个 token，含内部空格）。
pub fn parse_pam_line(line: &str) -> Option<PamLine> {
    // 智能分词：遇到 `[` 开始的 token，若未以 `]` 结尾则继续合并后续 token，
    // 直到找到以 `]` 结尾的 token（含内部空格的高级 control）。
    let raw_tokens: Vec<&str> = line.split_whitespace().collect();
    if raw_tokens.len() < 3 {
        return None;
    }
    let line_type = PamLineType::from_str(raw_tokens[0])?;

    // 合并 bracket token：tokens[1] 可能是 `required` 或 `[key=val ...]`
    let mut control_str = String::new();
    let mut idx = 1;
    if raw_tokens[idx].starts_with('[') {
        control_str = raw_tokens[idx].to_string();
        idx += 1;
        // 若未以 `]` 结尾，继续合并后续 token
        while !control_str.ends_with(']') && idx < raw_tokens.len() {
            control_str.push(' ');
            control_str.push_str(raw_tokens[idx]);
            idx += 1;
        }
    } else {
        control_str = raw_tokens[idx].to_string();
        idx += 1;
    }
    if idx >= raw_tokens.len() {
        return None; // 缺 module
    }
    let control = PamControl::from_token(&control_str);
    let module = raw_tokens[idx].to_string();
    let args: Vec<String> = raw_tokens[idx + 1..]
        .iter()
        .map(|s| s.to_string())
        .collect();
    Some(PamLine {
        line_type,
        control,
        module,
        args,
    })
}

// ─── 凭据验证 ────────────────────────────────────────────────────────────────

/// 验证用户凭据（用户名+密码）。
///
/// 调用 `pamtester <service> <username> authenticate`，密码经 stdin 传入
/// （不进命令行参数，防 `ps` 泄漏）。exit 0 = valid，非 0 = invalid。
///
/// **安全**：本函数不记录密码到任何日志或返回值。`reason` 字段只含
/// pamtester 的 stderr 摘要（已剔除密码）。
pub fn validate_credential(
    service: &str,
    username: &str,
    password: &str,
) -> Result<CredentialCheckResult, AuthError> {
    if !is_valid_service_name(service) {
        return Err(AuthError::InvalidServiceName(service.to_string()));
    }
    if username.is_empty() {
        return Err(AuthError::Parse("username is empty".to_string()));
    }
    if !has_pamtester() {
        return Err(AuthError::PamtesterNotInstalled);
    }
    // pamtester login <username> authenticate
    // -x 选项让 pamtester 从 stdin 读密码（不交互 prompt）
    let mut child = Command::new("pamtester")
        .arg(service)
        .arg(username)
        .arg("authenticate")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| AuthError::CommandFailed(format!("pamtester spawn: {e}")))?;
    // 写密码到 stdin
    if let Some(mut stdin) = child.stdin.take() {
        // 不区分写失败（密码短/长都可能）— 只尝试一次
        let _ = stdin.write_all(password.as_bytes());
        let _ = stdin.write_all(b"\n");
    }
    let output = child
        .wait_with_output()
        .map_err(|e| AuthError::CommandFailed(format!("pamtester wait: {e}")))?;
    let valid = output.status.success();
    let reason = if valid {
        None
    } else {
        // 取 stderr 末尾一行作为原因（剔除密码 — pamtester stderr 不含密码）
        let stderr = String::from_utf8_lossy(&output.stderr);
        let last = stderr.lines().last().unwrap_or("authentication failed").trim();
        // 截断超长原因，防信息泄漏
        let truncated = if last.len() > 200 {
            format!("{}...", &last[..200])
        } else {
            last.to_string()
        };
        Some(truncated)
    };
    Ok(CredentialCheckResult {
        username: username.to_string(),
        valid,
        reason,
    })
}

// ─── 会话查询 ────────────────────────────────────────────────────────────────

/// 列出当前所有登录会话（`loginctl list-sessions`）。
pub fn list_sessions() -> Result<Vec<LoginSession>, AuthError> {
    if !has_loginctl() {
        return Err(AuthError::LoginctlNotInstalled);
    }
    let output = Command::new("loginctl")
        .args(["list-sessions", "--no-legend", "--plain"])
        .output()
        .map_err(|e| AuthError::CommandFailed(format!("loginctl list-sessions: {e}")))?;
    if !output.status.success() {
        return Err(AuthError::CommandFailed(format!(
            "loginctl list-sessions exited {:?}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|_| AuthError::CommandFailed("invalid utf-8".to_string()))?;
    parse_list_sessions(&text)
}

/// 查询某会话详情（`loginctl show-session <id>`）。
pub fn show_session(session_id: &str) -> Result<LoginSession, AuthError> {
    if !has_loginctl() {
        return Err(AuthError::LoginctlNotInstalled);
    }
    if session_id.is_empty() || session_id.len() > 64 {
        return Err(AuthError::Parse(format!("invalid session id: {session_id}")));
    }
    let output = Command::new("loginctl")
        .args(["show-session", session_id])
        .output()
        .map_err(|e| AuthError::CommandFailed(format!("loginctl show-session: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("Failed to get session") || stderr.contains("No session") {
            return Err(AuthError::SessionNotFound(session_id.to_string()));
        }
        return Err(AuthError::CommandFailed(format!(
            "loginctl show-session exited {:?}: {stderr}",
            output.status
        )));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|_| AuthError::CommandFailed("invalid utf-8".to_string()))?;
    parse_show_session(session_id, &text)
}

/// 解析 `loginctl list-sessions --plain --no-legend` 输出。
///
/// 格式：`SESSION UID USER SEAT TTY` （列由空格分隔，--plain 不画表格线）
pub fn parse_list_sessions(text: &str) -> Result<Vec<LoginSession>, AuthError> {
    let mut sessions = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 3 {
            continue;
        }
        // SESSION UID USER [SEAT] [TTY]
        let session_id = parts[0].to_string();
        let uid: u32 = parts[1].parse().unwrap_or(0);
        let username = parts[2].to_string();
        let seat = parts.get(3).filter(|s| !s.is_empty()).map(|s| s.to_string());
        let tty = parts.get(4).filter(|s| !s.is_empty()).map(|s| s.to_string());
        sessions.push(LoginSession {
            session_id,
            uid,
            username,
            seat,
            tty,
            remote_host: None,
            state: "unknown".to_string(),
            login_time: None,
        });
    }
    Ok(sessions)
}

/// 解析 `loginctl show-session <id>` 输出（key=value per line）。
pub fn parse_show_session(session_id: &str, text: &str) -> Result<LoginSession, AuthError> {
    let mut uid: u32 = 0;
    let mut username = String::new();
    let mut seat: Option<String> = None;
    let mut tty: Option<String> = None;
    let mut remote_host: Option<String> = None;
    let mut state = "unknown".to_string();
    let mut login_time: Option<u64> = None;

    for line in text.lines() {
        let line = line.trim();
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            match k {
                "UID" => uid = v.parse().unwrap_or(0),
                "Name" | "USER" | "user" => {
                    if username.is_empty() {
                        username = v.to_string();
                    }
                }
                "Seat" => seat = if v.is_empty() { None } else { Some(v.to_string()) },
                "TTY" => tty = if v.is_empty() { None } else { Some(v.to_string()) },
                "RemoteHost" => {
                    remote_host = if v.is_empty() { None } else { Some(v.to_string()) }
                }
                "State" => state = v.to_string(),
                "Timestamp" | "RealtimeTimestamp" => {
                    // systemd 时间戳是微秒，转秒
                    if let Ok(us) = v.parse::<u64>() {
                        login_time = Some(us / 1_000_000);
                    }
                }
                _ => {}
            }
        }
    }
    if username.is_empty() {
        // fallback：用 UID 作为占位
        username = format!("uid-{uid}");
    }
    Ok(LoginSession {
        session_id: session_id.to_string(),
        uid,
        username,
        seat,
        tty,
        remote_host,
        state,
        login_time,
    })
}

// ─── login.defs ──────────────────────────────────────────────────────────────

const LOGIN_DEFS_PATH: &str = "/etc/login.defs";

/// 解析 `/etc/login.defs`。
///
/// 格式：`KEY VALUE`（# 开头为注释，KEY 大写）。
/// 常见键映射到结构体字段，未识别键进 `extra`。
/// 文件不存在时返回默认值（容器/非 Linux 环境兜底），不报错。
pub fn parse_login_defs() -> Result<LoginDefs, AuthError> {
    match std::fs::read_to_string(LOGIN_DEFS_PATH) {
        Ok(text) => Ok(parse_login_defs_text(&text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(LoginDefs::default()),
        Err(e) => Err(AuthError::Io(format!("read {LOGIN_DEFS_PATH}: {e}"))),
    }
}

/// 解析 login.defs 文本 → LoginDefs。
pub fn parse_login_defs_text(text: &str) -> LoginDefs {
    let mut defs = LoginDefs::default();
    let mut extra = HashMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 2 {
            continue;
        }
        let key = parts[0];
        let val = parts[1];
        match key {
            "UID_MIN" => defs.uid_min = val.parse().unwrap_or(defs.uid_min),
            "UID_MAX" => defs.uid_max = val.parse().unwrap_or(defs.uid_max),
            "GID_MIN" => defs.gid_min = val.parse().unwrap_or(defs.gid_min),
            "GID_MAX" => defs.gid_max = val.parse().unwrap_or(defs.gid_max),
            "PASS_MIN_LEN" => defs.pass_min_len = val.parse().unwrap_or(defs.pass_min_len),
            "PASS_MAX_DAYS" => defs.pass_max_days = val.parse().unwrap_or(defs.pass_max_days),
            "PASS_MIN_DAYS" => defs.pass_min_days = val.parse().unwrap_or(defs.pass_min_days),
            "PASS_WARN_AGE" => defs.pass_warn_age = val.parse().unwrap_or(defs.pass_warn_age),
            "UMASK" => {
                // umask 可能是 022 或 0022，按八进制解析
                defs.umask = u32::from_str_radix(val, 8).unwrap_or(defs.umask)
            }
            _ => {
                extra.insert(key.to_string(), val.to_string());
            }
        }
    }
    defs.extra = extra;
    defs
}

// ─── 内部 helper ─────────────────────────────────────────────────────────────

fn has_pamtester() -> bool {
    std::path::Path::new("/usr/bin/pamtester").exists()
        || std::path::Path::new("/usr/local/bin/pamtester").exists()
        || which_in_path("pamtester")
}

fn has_loginctl() -> bool {
    std::path::Path::new("/usr/bin/loginctl").exists()
        || std::path::Path::new("/bin/loginctl").exists()
        || which_in_path("loginctl")
}

fn which_in_path(name: &str) -> bool {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in path_var.split(':') {
            if std::path::Path::new(dir).join(name).exists() {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    // ─── 服务名校验 ─────────────────────────────────────────────────────────

    #[test]
    fn valid_service_names_accepted() {
        assert!(is_valid_service_name("login"));
        assert!(is_valid_service_name("cosmic-greeter"));
        assert!(is_valid_service_name("sshd"));
        assert!(is_valid_service_name("su"));
        assert!(is_valid_service_name("common-auth"));
    }

    #[test]
    fn invalid_service_names_rejected() {
        assert!(!is_valid_service_name(""));
        assert!(!is_valid_service_name("foo/bar")); // 路径穿越
        assert!(!is_valid_service_name("../etc/passwd"));
        assert!(!is_valid_service_name("foo bar")); // 空格
        assert!(!is_valid_service_name("foo.bar")); // 点
        assert!(!is_valid_service_name(&"x".repeat(65))); // 过长
    }

    // ─── PAM 配置解析 ─────────────────────────────────────────────────────────

    #[test]
    fn parse_pam_line_basic() {
        let line = "auth required pam_unix.so";
        let pl = parse_pam_line(line).unwrap();
        assert_eq!(pl.line_type, PamLineType::Auth);
        assert_eq!(pl.control, PamControl::Required);
        assert_eq!(pl.module, "pam_unix.so");
        assert!(pl.args.is_empty());
    }

    #[test]
    fn parse_pam_line_with_args() {
        let line = "password sufficient pam_unix.so sha512 shadow nullok try_first_pass";
        let pl = parse_pam_line(line).unwrap();
        assert_eq!(pl.line_type, PamLineType::Password);
        assert_eq!(pl.control, PamControl::Sufficient);
        assert_eq!(pl.module, "pam_unix.so");
        assert_eq!(pl.args.len(), 4);
        assert_eq!(pl.args[0], "sha512");
        assert_eq!(pl.args[3], "try_first_pass");
    }

    #[test]
    fn parse_pam_line_advanced_control() {
        let line = "auth [success=ok new_authtok_reqd=ok ignore=ignore default=bad] pam_unix.so";
        let pl = parse_pam_line(line).unwrap();
        assert_eq!(pl.line_type, PamLineType::Auth);
        assert!(matches!(pl.control, PamControl::Advanced(_)));
        if let PamControl::Advanced(s) = &pl.control {
            assert!(s.starts_with('['));
            assert!(s.ends_with(']'));
        }
        assert_eq!(pl.module, "pam_unix.so");
    }

    #[test]
    fn parse_pam_config_skips_comments_and_blanks() {
        let text = r#"# PAM config for login
#
auth required pam_unix.so
# another comment
account required pam_unix.so
"#;
        let lines = parse_pam_config(text);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].line_type, PamLineType::Auth);
        assert_eq!(lines[1].line_type, PamLineType::Account);
    }

    #[test]
    fn render_pam_service_roundtrip() {
        let config = PamServiceConfig {
            service_name: "test-svc".to_string(),
            lines: vec![
                PamLine {
                    line_type: PamLineType::Auth,
                    control: PamControl::Required,
                    module: "pam_unix.so".to_string(),
                    args: vec![],
                },
                PamLine {
                    line_type: PamLineType::Account,
                    control: PamControl::Required,
                    module: "pam_unix.so".to_string(),
                    args: vec![],
                },
            ],
        };
        let rendered = render_pam_service(&config).unwrap();
        assert!(rendered.contains("# PAM config for test-svc"));
        assert!(rendered.contains("auth required pam_unix.so"));
        assert!(rendered.contains("account required pam_unix.so"));
        // 重新解析应等价
        let reparsed = parse_pam_config(&rendered);
        assert_eq!(reparsed.len(), 2);
        assert_eq!(reparsed[0], config.lines[0]);
    }

    #[test]
    fn render_pam_service_rejects_invalid_name() {
        let config = PamServiceConfig {
            service_name: "bad/name".to_string(),
            lines: vec![],
        };
        assert!(render_pam_service(&config).is_err());
    }

    // ─── 会话解析 ─────────────────────────────────────────────────────────────

    #[test]
    fn parse_list_sessions_extracts_fields() {
        // --no-legend 输出无表头：SESSION UID USER SEAT TTY（5 列，可空缺）
        let sample = r#"2       1000 alice seat0 tty2
3       1001 bob   seat0 tty3
4       1000 alice       "#;
        let sessions = parse_list_sessions(sample).unwrap();
        assert_eq!(sessions.len(), 3);
        assert_eq!(sessions[0].session_id, "2");
        assert_eq!(sessions[0].uid, 1000);
        assert_eq!(sessions[0].username, "alice");
        assert_eq!(sessions[0].seat.as_deref(), Some("seat0"));
        assert_eq!(sessions[0].tty.as_deref(), Some("tty2"));
        // 第 3 行无 tty
        assert_eq!(sessions[2].tty, None);
    }

    #[test]
    fn parse_show_session_keyvalue() {
        let sample = r#"UID=1000
Name=alice
Seat=seat0
TTY=tty2
RemoteHost=
State=active
Timestamp=1700000000000000
"#;
        let s = parse_show_session("5", sample).unwrap();
        assert_eq!(s.session_id, "5");
        assert_eq!(s.uid, 1000);
        assert_eq!(s.username, "alice");
        assert_eq!(s.seat.as_deref(), Some("seat0"));
        assert_eq!(s.tty.as_deref(), Some("tty2"));
        assert_eq!(s.remote_host, None); // 空字符串 → None
        assert_eq!(s.state, "active");
        assert_eq!(s.login_time, Some(1700000000)); // 微秒 → 秒
    }

    #[test]
    fn parse_show_session_empty_seat() {
        let sample = "UID=0\nName=root\nSeat=\nState=active\n";
        let s = parse_show_session("1", sample).unwrap();
        assert_eq!(s.uid, 0);
        assert_eq!(s.username, "root");
        assert_eq!(s.seat, None);
    }

    #[test]
    fn parse_show_session_fallback_uid_when_no_name() {
        // 若 Name 缺失，username 退化为 uid-<uid>
        let sample = "UID=1000\nState=active\n";
        let s = parse_show_session("7", sample).unwrap();
        assert_eq!(s.uid, 1000);
        assert_eq!(s.username, "uid-1000");
    }

    // ─── login.defs 解析 ──────────────────────────────────────────────────────

    #[test]
    fn parse_login_defs_text_basic() {
        let text = r#"# /etc/login.defs
UID_MIN 1000
UID_MAX 59999
GID_MIN 1000
GID_MAX 59999
PASS_MIN_LEN 8
PASS_MAX_DAYS 90
PASS_MIN_DAYS 1
PASS_WARN_AGE 14
UMASK 027
DEFAULT_HOME yes
"#;
        let defs = parse_login_defs_text(text);
        assert_eq!(defs.uid_min, 1000);
        assert_eq!(defs.uid_max, 59999);
        assert_eq!(defs.gid_min, 1000);
        assert_eq!(defs.pass_min_len, 8);
        assert_eq!(defs.pass_max_days, 90);
        assert_eq!(defs.pass_min_days, 1);
        assert_eq!(defs.pass_warn_age, 14);
        assert_eq!(defs.umask, 0o027); // 八进制
        assert_eq!(defs.extra.get("DEFAULT_HOME"), Some(&"yes".to_string()));
    }

    #[test]
    fn parse_login_defs_text_skips_comments_and_blanks() {
        let text = r#"# comment

UID_MIN 5000
# another
UMASK 022
"#;
        let defs = parse_login_defs_text(text);
        assert_eq!(defs.uid_min, 5000);
        assert_eq!(defs.umask, 0o022);
        assert!(defs.extra.is_empty());
    }

    #[test]
    fn parse_login_defs_text_uses_defaults_for_missing() {
        let text = "";
        let defs = parse_login_defs_text(text);
        // 默认值
        assert_eq!(defs.uid_min, 1000);
        assert_eq!(defs.uid_max, 59999);
        assert_eq!(defs.umask, 0o022);
    }

    // ─── 错误路径 ─────────────────────────────────────────────────────────────

    #[test]
    fn validate_credential_rejects_invalid_service_name() {
        let result = validate_credential("bad/name", "alice", "pw");
        assert!(matches!(result, Err(AuthError::InvalidServiceName(_))));
    }

    #[test]
    fn validate_credential_rejects_empty_username() {
        let result = validate_credential("login", "", "pw");
        assert!(matches!(result, Err(AuthError::Parse(_))));
    }
}
