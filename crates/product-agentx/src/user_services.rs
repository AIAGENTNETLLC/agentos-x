//! F-5：用户级 services 管理 agent 工具底层。
//!
//! 让 agent 能为用户启用/停用/查询 systemd --user units（如 IM 客户端、自启脚本、
//! 后台同步服务等），与 F-1 创建的用户配套。
//!
//! 设计原则：
//! - 调用 `systemctl --user` 命令（需 XDG_RUNTIME_DIR 与 DBUS_SESSION_BUS_ADDRESS）；
//! - 单元文件管理：写入 `~/.config/systemd/user/<name>.service`，daemon-reload 后启用；
//! - 模板渲染：标准 [Unit]/[Service]/[Install] 三段；
//! - 失败返回结构化错误字符串，不 panic；
//! - 单测通过模板渲染 + systemctl 输出解析实现，不真调系统命令。

use std::process::Command;

/// 用户 service 操作错误。
#[derive(Debug, thiserror::Error)]
pub enum UserServiceError {
    #[error("systemctl not in PATH (need systemd installed)")]
    NotInstalled,
    #[error("invalid unit name `{0}`: must end with .service, length 1-200")]
    InvalidName(String),
    #[error("unit `{0}` not found")]
    NotFound(String),
    #[error("systemctl command failed: {0}")]
    CommandFailed(String),
    #[error("io error: {0}")]
    Io(String),
}

/// 用户 service 定义（用于生成 .service 单元文件）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UserServiceDefinition {
    /// 单元名，必须以 `.service` 结尾，如 `agentx-sync.service`。
    pub unit_name: String,
    /// 描述。
    pub description: String,
    /// 要执行的命令（ExecStart）。
    pub exec_start: String,
    /// 可选 ExecStop 命令。
    pub exec_stop: Option<String>,
    /// 可选工作目录。
    pub working_directory: Option<String>,
    /// 可选用户环境变量（KEY=VALUE）。
    pub environment: Vec<String>,
    /// 是否在失败时自动重启。
    pub restart: bool,
    /// 重启间隔秒数（默认 5）。
    pub restart_sec: Option<u32>,
    /// 是否开机自启（`systemctl --user enable`）。
    pub enable_at_boot: bool,
    /// 可选 After 依赖列表，如 `["network.target"]`。
    pub after: Vec<String>,
    /// 可选 Wants 依赖列表。
    pub wants: Vec<String>,
}

/// service 运行状态快照。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UserServiceStatus {
    pub unit_name: String,
    /// load state（loaded / not-found / masked）。
    pub load_state: String,
    /// active state（active / inactive / failed / activating）。
    pub active_state: String,
    /// sub state（running / dead / exited）。
    pub sub_state: String,
    /// 是否开机自启。
    pub enabled: bool,
    /// 主 PID（如运行中）。
    pub main_pid: Option<u32>,
    /// 描述。
    pub description: String,
}

/// 校验单元名合法性（必须以 .service 结尾，长度合理）。
pub fn is_valid_unit_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 200 {
        return false;
    }
    name.ends_with(".service")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' || c == '@')
}

/// 渲染 systemd 用户 service 单元文件内容。
pub fn render_unit_file(def: &UserServiceDefinition) -> Result<String, UserServiceError> {
    if !is_valid_unit_name(&def.unit_name) {
        return Err(UserServiceError::InvalidName(def.unit_name.clone()));
    }
    let mut s = String::new();
    s.push_str("[Unit]\n");
    s.push_str(&format!("Description={}\n", def.description));
    if !def.after.is_empty() {
        s.push_str(&format!("After={}\n", def.after.join(" ")));
    }
    if !def.wants.is_empty() {
        s.push_str(&format!("Wants={}\n", def.wants.join(" ")));
    }
    s.push_str("\n[Service]\n");
    s.push_str(&format!("ExecStart={}\n", def.exec_start));
    if let Some(ref stop) = def.exec_stop {
        s.push_str(&format!("ExecStop={stop}\n"));
    }
    if let Some(ref wd) = def.working_directory {
        s.push_str(&format!("WorkingDirectory={wd}\n"));
    }
    for env in &def.environment {
        s.push_str(&format!("Environment={env}\n"));
    }
    s.push_str("Type=simple\n");
    if def.restart {
        s.push_str("Restart=on-failure\n");
        s.push_str(&format!(
            "RestartSec={}\n",
            def.restart_sec.unwrap_or(5)
        ));
    }
    s.push_str("\n[Install]\n");
    s.push_str("WantedBy=default.target\n");
    Ok(s)
}

/// 把单元文件写入用户配置目录并 daemon-reload。
///
/// `user_home` 为目标用户的家目录路径（如 `/home/alice`）。
/// 单元文件落到 `~/.config/systemd/user/<unit_name>`。
pub fn install_unit(
    def: &UserServiceDefinition,
    user_home: &std::path::Path,
) -> Result<std::path::PathBuf, UserServiceError> {
    let content = render_unit_file(def)?;
    let unit_dir = user_home.join(".config/systemd/user");
    std::fs::create_dir_all(&unit_dir)
        .map_err(|e| UserServiceError::Io(format!("mkdir {}: {e}", unit_dir.display())))?;
    let unit_path = unit_dir.join(&def.unit_name);
    std::fs::write(&unit_path, &content)
        .map_err(|e| UserServiceError::Io(format!("write {}: {e}", unit_path.display())))?;
    daemon_reload()?;
    if def.enable_at_boot {
        enable_unit(&def.unit_name)?;
    }
    Ok(unit_path)
}

/// 卸载单元文件并 daemon-reload。
pub fn uninstall_unit(unit_name: &str) -> Result<(), UserServiceError> {
    if !is_valid_unit_name(unit_name) {
        return Err(UserServiceError::InvalidName(unit_name.to_string()));
    }
    // 先 stop + disable
    let _ = stop_unit(unit_name);
    let _ = disable_unit(unit_name);
    daemon_reload()
}

/// `systemctl --user daemon-reload`
pub fn daemon_reload() -> Result<(), UserServiceError> {
    if !has_systemctl() {
        return Err(UserServiceError::NotInstalled);
    }
    run_systemctl(&["daemon-reload"])
}

/// `systemctl --user start <unit>`
pub fn start_unit(unit: &str) -> Result<(), UserServiceError> {
    if !is_valid_unit_name(unit) {
        return Err(UserServiceError::InvalidName(unit.to_string()));
    }
    run_systemctl(&["start", unit])
}

/// `systemctl --user stop <unit>`
pub fn stop_unit(unit: &str) -> Result<(), UserServiceError> {
    if !is_valid_unit_name(unit) {
        return Err(UserServiceError::InvalidName(unit.to_string()));
    }
    run_systemctl(&["stop", unit])
}

/// `systemctl --user restart <unit>`
pub fn restart_unit(unit: &str) -> Result<(), UserServiceError> {
    if !is_valid_unit_name(unit) {
        return Err(UserServiceError::InvalidName(unit.to_string()));
    }
    run_systemctl(&["restart", unit])
}

/// `systemctl --user enable <unit>`
pub fn enable_unit(unit: &str) -> Result<(), UserServiceError> {
    if !is_valid_unit_name(unit) {
        return Err(UserServiceError::InvalidName(unit.to_string()));
    }
    run_systemctl(&["enable", unit])
}

/// `systemctl --user disable <unit>`
pub fn disable_unit(unit: &str) -> Result<(), UserServiceError> {
    if !is_valid_unit_name(unit) {
        return Err(UserServiceError::InvalidName(unit.to_string()));
    }
    run_systemctl(&["disable", unit])
}

/// 查询单元状态（`systemctl --user show <unit>`）。
pub fn status_unit(unit: &str) -> Result<UserServiceStatus, UserServiceError> {
    if !is_valid_unit_name(unit) {
        return Err(UserServiceError::InvalidName(unit.to_string()));
    }
    if !has_systemctl() {
        return Err(UserServiceError::NotInstalled);
    }
    let output = Command::new("systemctl")
        .args(["--user", "show", unit])
        .output()
        .map_err(|e| UserServiceError::CommandFailed(format!("systemctl show: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("not loaded") || stderr.contains("No unit") {
            return Err(UserServiceError::NotFound(unit.to_string()));
        }
        return Err(UserServiceError::CommandFailed(format!(
            "systemctl show exited {:?}: {stderr}",
            output.status
        )));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|_| UserServiceError::CommandFailed("invalid utf-8".to_string()))?;
    parse_systemctl_show(unit, &text)
}

/// 列出当前用户的所有 user services。
pub fn list_units() -> Result<Vec<UserServiceStatus>, UserServiceError> {
    if !has_systemctl() {
        return Err(UserServiceError::NotInstalled);
    }
    let output = Command::new("systemctl")
        .args(["--user", "list-units", "--type=service", "--all", "--no-pager", "--plain"])
        .output()
        .map_err(|e| UserServiceError::CommandFailed(format!("systemctl list-units: {e}")))?;
    if !output.status.success() {
        return Err(UserServiceError::CommandFailed(format!(
            "systemctl list-units exited {:?}",
            output.status
        )));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|_| UserServiceError::CommandFailed("invalid utf-8".to_string()))?;
    parse_list_units(&text)
}

/// 解析 `systemctl --user show <unit>` 输出。
pub fn parse_systemctl_show(unit: &str, text: &str) -> Result<UserServiceStatus, UserServiceError> {
    let mut load_state = String::new();
    let mut active_state = String::new();
    let mut sub_state = String::new();
    let mut unit_file_state = String::new();
    let mut main_pid: Option<u32> = None;
    let mut description = String::new();

    for line in text.lines() {
        let line = line.trim();
        if let Some((key, val)) = line.split_once('=') {
            let key = key.trim();
            let val = val.trim();
            match key {
                "LoadState" => load_state = val.to_string(),
                "ActiveState" => active_state = val.to_string(),
                "SubState" => sub_state = val.to_string(),
                "UnitFileState" => unit_file_state = val.to_string(),
                "MainPID" => main_pid = val.parse().ok().filter(|&p: &u32| p > 0),
                "Description" => description = val.to_string(),
                _ => {}
            }
        }
    }

    if load_state == "not-found" {
        return Err(UserServiceError::NotFound(unit.to_string()));
    }

    Ok(UserServiceStatus {
        unit_name: unit.to_string(),
        load_state,
        active_state,
        sub_state,
        enabled: unit_file_state == "enabled",
        main_pid,
        description,
    })
}

/// 解析 `systemctl --user list-units` 表格输出。
pub fn parse_list_units(text: &str) -> Result<Vec<UserServiceStatus>, UserServiceError> {
    let mut units = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("UNIT") || line.starts_with("Legend") {
            continue;
        }
        // 格式: UNIT LOAD ACTIVE SUB DESCRIPTION
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 {
            continue;
        }
        let unit_name = parts[0];
        if !unit_name.ends_with(".service") {
            continue;
        }
        let description = parts[4..].join(" ");
        units.push(UserServiceStatus {
            unit_name: unit_name.to_string(),
            load_state: parts[1].to_string(),
            active_state: parts[2].to_string(),
            sub_state: parts[3].to_string(),
            enabled: false, // list-units 不显示 enabled 状态，需单独查询
            main_pid: None,
            description,
        });
    }
    Ok(units)
}

// ─── 内部 helper ─────────────────────────────────────────────────────────────

fn has_systemctl() -> bool {
    std::path::Path::new("/usr/bin/systemctl").exists()
        || std::path::Path::new("/bin/systemctl").exists()
        || which_in_path("systemctl")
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

fn run_systemctl(args: &[&str]) -> Result<(), UserServiceError> {
    let full_args: Vec<&str> = std::iter::once(&"--user").copied().chain(args.iter().copied()).collect();
    let output = Command::new("systemctl")
        .args(&full_args)
        .output()
        .map_err(|e| UserServiceError::CommandFailed(format!("systemctl: {e}")))?;
    if !output.status.success() {
        return Err(UserServiceError::CommandFailed(format!(
            "systemctl {} exited {:?}: {}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── 单元名校验 ─────────────────────────────────────────────────────────────

    #[test]
    fn valid_unit_names_accepted() {
        assert!(is_valid_unit_name("agentx-sync.service"));
        assert!(is_valid_unit_name("imap-pull@alice.service"));
        assert!(is_valid_unit_name("a.service"));
    }

    #[test]
    fn invalid_unit_names_rejected() {
        assert!(!is_valid_unit_name(""));
        assert!(!is_valid_unit_name("agentx-sync")); // 缺 .service
        assert!(!is_valid_unit_name("agentx.sync")); // 后缀错误
        assert!(!is_valid_unit_name("agentx sync.service")); // 含空格
        assert!(!is_valid_unit_name(&format!("{}.service", "x".repeat(200)))); // 过长
    }

    // ── 单元文件渲染 ───────────────────────────────────────────────────────────

    #[test]
    fn render_unit_file_basic() {
        let def = UserServiceDefinition {
            unit_name: "test.service".to_string(),
            description: "Test Service".to_string(),
            exec_start: "/usr/bin/sleep 60".to_string(),
            exec_stop: None,
            working_directory: None,
            environment: vec![],
            restart: false,
            restart_sec: None,
            enable_at_boot: false,
            after: vec![],
            wants: vec![],
        };
        let content = render_unit_file(&def).unwrap();
        assert!(content.contains("[Unit]"));
        assert!(content.contains("Description=Test Service"));
        assert!(content.contains("[Service]"));
        assert!(content.contains("ExecStart=/usr/bin/sleep 60"));
        assert!(content.contains("Type=simple"));
        assert!(content.contains("[Install]"));
        assert!(content.contains("WantedBy=default.target"));
        assert!(!content.contains("Restart="));
    }

    #[test]
    fn render_unit_file_with_restart_and_env() {
        let def = UserServiceDefinition {
            unit_name: "agentx-sync.service".to_string(),
            description: "AgentX Sync".to_string(),
            exec_start: "/opt/agentx/bin/sync".to_string(),
            exec_stop: Some("/opt/agentx/bin/sync --stop".to_string()),
            working_directory: Some("/var/lib/agentx".to_string()),
            environment: vec!["RUST_LOG=debug".to_string(), "SYNC_INTERVAL=60".to_string()],
            restart: true,
            restart_sec: Some(10),
            enable_at_boot: true,
            after: vec!["network.target".to_string()],
            wants: vec!["network-online.target".to_string()],
        };
        let content = render_unit_file(&def).unwrap();
        assert!(content.contains("After=network.target"));
        assert!(content.contains("Wants=network-online.target"));
        assert!(content.contains("ExecStop=/opt/agentx/bin/sync --stop"));
        assert!(content.contains("WorkingDirectory=/var/lib/agentx"));
        assert!(content.contains("Environment=RUST_LOG=debug"));
        assert!(content.contains("Environment=SYNC_INTERVAL=60"));
        assert!(content.contains("Restart=on-failure"));
        assert!(content.contains("RestartSec=10"));
    }

    #[test]
    fn render_unit_file_rejects_invalid_name() {
        let def = UserServiceDefinition {
            unit_name: "bad-name".to_string(), // 缺 .service
            description: "x".to_string(),
            exec_start: "/bin/true".to_string(),
            exec_stop: None,
            working_directory: None,
            environment: vec![],
            restart: false,
            restart_sec: None,
            enable_at_boot: false,
            after: vec![],
            wants: vec![],
        };
        assert!(render_unit_file(&def).is_err());
    }

    // ── systemctl show 解析 ───────────────────────────────────────────────────

    #[test]
    fn parse_systemctl_show_running_service() {
        let sample = r#"Id=agentx-sync.service
Names=agentx-sync.service
Description=AgentX Sync Daemon
LoadState=loaded
ActiveState=active
SubState=running
UnitFileState=enabled
MainPID=12345
"#;
        let status = parse_systemctl_show("agentx-sync.service", sample).unwrap();
        assert_eq!(status.unit_name, "agentx-sync.service");
        assert_eq!(status.load_state, "loaded");
        assert_eq!(status.active_state, "active");
        assert_eq!(status.sub_state, "running");
        assert!(status.enabled);
        assert_eq!(status.main_pid, Some(12345));
        assert_eq!(status.description, "AgentX Sync Daemon");
    }

    #[test]
    fn parse_systemctl_show_stopped_service() {
        let sample = r#"Id=foo.service
Description=Foo
LoadState=loaded
ActiveState=inactive
SubState=dead
UnitFileState=disabled
MainPID=0
"#;
        let status = parse_systemctl_show("foo.service", sample).unwrap();
        assert_eq!(status.active_state, "inactive");
        assert_eq!(status.sub_state, "dead");
        assert!(!status.enabled);
        assert_eq!(status.main_pid, None);
    }

    #[test]
    fn parse_systemctl_show_not_found() {
        let sample = "LoadState=not-found\n";
        let result = parse_systemctl_show("nope.service", sample);
        assert!(matches!(result, Err(UserServiceError::NotFound(_))));
    }

    #[test]
    fn parse_list_units_extracts_services() {
        let sample = r#"UNIT                  LOAD   ACTIVE SUB     DESCRIPTION
agentx-sync.service   loaded active running AgentX Sync Daemon
ssh-agent.service     loaded active running OpenSSH Agent
pulseaudio.service    loaded active running PulseAudio Sound Server

Legend: LOAD → Reflects whether the unit file was properly loaded.
"#;
        let units = parse_list_units(sample).unwrap();
        assert_eq!(units.len(), 3);
        assert_eq!(units[0].unit_name, "agentx-sync.service");
        assert_eq!(units[0].active_state, "active");
        assert_eq!(units[0].sub_state, "running");
        assert_eq!(units[0].description, "AgentX Sync Daemon");
    }

    #[test]
    fn parse_list_units_skips_non_service() {
        let sample = r#"UNIT                  LOAD   ACTIVE SUB     DESCRIPTION
agentx-sync.service   loaded active running AgentX Sync Daemon
foo.timer             loaded active waiting Foo Timer
bar.socket            loaded active running Bar Socket
"#;
        let units = parse_list_units(sample).unwrap();
        assert_eq!(units.len(), 1); // 只保留 .service
    }
}
