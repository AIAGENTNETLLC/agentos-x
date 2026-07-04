//! F-1：用户/组管理 agent 工具底层。
//!
//! 让 agent 能在 AgentOS X 多用户场景下创建/查询/修改人类用户与组。
//!
//! 设计原则（与 desktop_env / cluster_network 一致）：
//! - 只依赖 `useradd` / `userdel` / `usermod` / `groupadd` / `gpasswd` / `passwd` 等
//!   常见发行版 CLI（需 root 权限运行，agent 进程必须有 sudo/capability）；
//! - 用户/组存在性查询通过解析 `/etc/passwd` 与 `/etc/group`（只读，不需 root）；
//! - 失败返回结构化错误字符串，不 panic；
//! - 单测通过解析样本文件 + mock 命令参数构造实现，不真调系统命令。
//!
//! 安全约束：
//! - 用户名/组名仅允许 `[a-z_][a-z0-9_-]*`，长度 1-32（与 useradd 一致）；
//! - 密码由调用方传入明文，经 stdin 喂给 `chpasswd`（不出现在命令行历史）；
//! - UID 范围默认 1000-59999（普通用户区），不允许创建 UID 0 或系统保留 UID。

use std::process::{Command, Stdio};

/// 用户/组操作错误。
#[derive(Debug, thiserror::Error)]
pub enum UserMgmtError {
    #[error("useradd/usermod/groupadd not in PATH (need root privileges)")]
    NotInstalled,
    #[error("invalid name `{0}`: must match [a-z_][a-z0-9_-]*, length 1-32")]
    InvalidName(String),
    #[error("invalid uid `{0}`: must be in 1000-59999")]
    InvalidUid(u32),
    #[error("user `{0}` already exists")]
    UserExists(String),
    #[error("user `{0}` not found")]
    UserNotFound(String),
    #[error("group `{0}` already exists")]
    GroupExists(String),
    #[error("group `{0}` not found")]
    GroupNotFound(String),
    #[error("command failed: {0}")]
    CommandFailed(String),
    #[error("io error: {0}")]
    Io(String),
}

/// 用户快照（解析 /etc/passwd 得到）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UserInfo {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub gecos: String,
    pub home: String,
    pub shell: String,
}

/// 组快照（解析 /etc/group 得到）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GroupInfo {
    pub name: String,
    pub gid: u32,
    /// 直接成员用户名列表（不展开嵌套组）。
    pub members: Vec<String>,
}

/// 创建用户参数。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CreateUserRequest {
    pub username: String,
    /// 可选 UID（不指定时由 useradd 自动分配）。
    pub uid: Option<u32>,
    /// 可选主组名（不指定时由 useradd 创建同名组）。
    pub primary_group: Option<String>,
    /// 补充组列表（如 video, render, seat）。
    pub supplementary_groups: Vec<String>,
    /// 登录 shell（默认 /bin/bash）。
    pub shell: Option<String>,
    /// 家目录（默认 /home/<username>）。
    pub home: Option<String>,
    /// GECOS 全名/备注。
    pub comment: Option<String>,
    /// 明文密码（经 chpasswd 设置；None 则禁用登录）。
    pub password: Option<String>,
}

/// 修改用户参数（所有字段可选，None 表示不修改）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModifyUserRequest {
    pub username: String,
    pub add_groups: Vec<String>,
    pub remove_groups: Vec<String>,
    pub new_shell: Option<String>,
    pub new_password: Option<String>,
}

/// 校验用户名/组名合法性（与 useradd 一致：`[a-z_][a-z0-9_-]*`，1-32 字符）。
pub fn is_valid_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 32 {
        return false;
    }
    let mut chars = name.chars();
    let first = chars.next().unwrap();
    if !(first.is_ascii_lowercase() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// 列出所有普通用户（UID ≥ 1000，排除系统用户与 nobody）。
pub fn list_users() -> Result<Vec<UserInfo>, UserMgmtError> {
    let content = std::fs::read_to_string("/etc/passwd")
        .map_err(|e| UserMgmtError::Io(format!("read /etc/passwd: {e}")))?;
    Ok(parse_passwd(&content)
        .into_iter()
        .filter(|u| u.uid >= 1000 && u.uid != 65534)
        .collect())
}

/// 列出所有用户（包括系统用户）。
pub fn list_all_users() -> Result<Vec<UserInfo>, UserMgmtError> {
    let content = std::fs::read_to_string("/etc/passwd")
        .map_err(|e| UserMgmtError::Io(format!("read /etc/passwd: {e}")))?;
    Ok(parse_passwd(&content))
}

/// 解析 /etc/passwd 内容为用户列表。
pub fn parse_passwd(content: &str) -> Vec<UserInfo> {
    content
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let parts: Vec<&str> = line.split(':').collect();
            if parts.len() < 7 {
                return None;
            }
            let uid: u32 = parts[2].parse().ok()?;
            let gid: u32 = parts[3].parse().ok()?;
            Some(UserInfo {
                name: parts[0].to_string(),
                uid,
                gid,
                gecos: parts[4].to_string(),
                home: parts[5].to_string(),
                shell: parts[6].to_string(),
            })
        })
        .collect()
}

/// 列出所有组。
pub fn list_groups() -> Result<Vec<GroupInfo>, UserMgmtError> {
    let content = std::fs::read_to_string("/etc/group")
        .map_err(|e| UserMgmtError::Io(format!("read /etc/group: {e}")))?;
    Ok(parse_group(&content))
}

/// 解析 /etc/group 内容为组列表。
pub fn parse_group(content: &str) -> Vec<GroupInfo> {
    content
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let parts: Vec<&str> = line.split(':').collect();
            if parts.len() < 4 {
                return None;
            }
            let gid: u32 = parts[2].parse().ok()?;
            let members = if parts[3].is_empty() {
                Vec::new()
            } else {
                parts[3].split(',').map(|s| s.to_string()).collect()
            };
            Some(GroupInfo {
                name: parts[0].to_string(),
                gid,
                members,
            })
        })
        .collect()
}

/// 查询单个用户。
pub fn get_user(name: &str) -> Result<UserInfo, UserMgmtError> {
    list_all_users()?
        .into_iter()
        .find(|u| u.name == name)
        .ok_or_else(|| UserMgmtError::UserNotFound(name.to_string()))
}

/// 查询单个组。
pub fn get_group(name: &str) -> Result<GroupInfo, UserMgmtError> {
    list_groups()?
        .into_iter()
        .find(|g| g.name == name)
        .ok_or_else(|| UserMgmtError::GroupNotFound(name.to_string()))
}

/// 创建用户。
pub fn create_user(req: &CreateUserRequest) -> Result<UserInfo, UserMgmtError> {
    if !is_valid_name(&req.username) {
        return Err(UserMgmtError::InvalidName(req.username.clone()));
    }
    if let Some(uid) = req.uid {
        if !(1000..=59999).contains(&uid) {
            return Err(UserMgmtError::InvalidUid(uid));
        }
    }
    // 已存在则报错
    if list_all_users()?.iter().any(|u| u.name == req.username) {
        return Err(UserMgmtError::UserExists(req.username.clone()));
    }

    let mut cmd = Command::new("useradd");
    cmd.arg("-m"); // 创建家目录
    if let Some(uid) = req.uid {
        cmd.arg("-u").arg(uid.to_string());
    }
    if let Some(ref g) = req.primary_group {
        cmd.arg("-g").arg(g);
    }
    if !req.supplementary_groups.is_empty() {
        cmd.arg("-G").arg(req.supplementary_groups.join(","));
    }
    let shell = req.shell.as_deref().unwrap_or("/bin/bash");
    cmd.arg("-s").arg(shell);
    if let Some(ref home) = req.home {
        cmd.arg("-d").arg(home);
    }
    if let Some(ref comment) = req.comment {
        cmd.arg("-c").arg(comment);
    }
    cmd.arg(&req.username);

    run_command(&mut cmd, "useradd")?;

    // 设置密码（如果有）
    if let Some(ref pwd) = req.password {
        set_password(&req.username, pwd)?;
    }

    get_user(&req.username)
}

/// 修改用户。
pub fn modify_user(req: &ModifyUserRequest) -> Result<UserInfo, UserMgmtError> {
    if !is_valid_name(&req.username) {
        return Err(UserMgmtError::InvalidName(req.username.clone()));
    }
    // 确认存在
    get_user(&req.username)?;

    if !req.add_groups.is_empty() {
        let mut cmd = Command::new("usermod");
        cmd.arg("-aG").arg(req.add_groups.join(","));
        cmd.arg(&req.username);
        run_command(&mut cmd, "usermod")?;
    }
    if !req.remove_groups.is_empty() {
        for g in &req.remove_groups {
            let mut cmd = Command::new("gpasswd");
            cmd.arg("-d").arg(&req.username).arg(g);
            let _ = run_command(&mut cmd, "gpasswd"); // 用户不在组中也算成功
        }
    }
    if let Some(ref shell) = req.new_shell {
        let mut cmd = Command::new("usermod");
        cmd.arg("-s").arg(shell).arg(&req.username);
        run_command(&mut cmd, "usermod")?;
    }
    if let Some(ref pwd) = req.new_password {
        set_password(&req.username, pwd)?;
    }

    get_user(&req.username)
}

/// 删除用户。
pub fn delete_user(name: &str, remove_home: bool) -> Result<(), UserMgmtError> {
    if !is_valid_name(name) {
        return Err(UserMgmtError::InvalidName(name.to_string()));
    }
    get_user(name)?; // 确认存在
    let mut cmd = Command::new("userdel");
    if remove_home {
        cmd.arg("-r");
    }
    cmd.arg(name);
    run_command(&mut cmd, "userdel")
}

/// 创建组。
pub fn create_group(name: &str, gid: Option<u32>) -> Result<GroupInfo, UserMgmtError> {
    if !is_valid_name(name) {
        return Err(UserMgmtError::InvalidName(name.to_string()));
    }
    if list_groups()?.iter().any(|g| g.name == name) {
        return Err(UserMgmtError::GroupExists(name.to_string()));
    }
    let mut cmd = Command::new("groupadd");
    if let Some(gid) = gid {
        cmd.arg("-g").arg(gid.to_string());
    }
    cmd.arg(name);
    run_command(&mut cmd, "groupadd")?;
    get_group(name)
}

/// 把用户加入组（`gpasswd -a user group`）。
pub fn add_user_to_group(user: &str, group: &str) -> Result<(), UserMgmtError> {
    if !is_valid_name(user) {
        return Err(UserMgmtError::InvalidName(user.to_string()));
    }
    if !is_valid_name(group) {
        return Err(UserMgmtError::InvalidName(group.to_string()));
    }
    let mut cmd = Command::new("gpasswd");
    cmd.arg("-a").arg(user).arg(group);
    run_command(&mut cmd, "gpasswd")
}

/// 从组中移除用户（`gpasswd -d user group`）。
pub fn remove_user_from_group(user: &str, group: &str) -> Result<(), UserMgmtError> {
    if !is_valid_name(user) {
        return Err(UserMgmtError::InvalidName(user.to_string()));
    }
    if !is_valid_name(group) {
        return Err(UserMgmtError::InvalidName(group.to_string()));
    }
    let mut cmd = Command::new("gpasswd");
    cmd.arg("-d").arg(user).arg(group);
    run_command(&mut cmd, "gpasswd")
}

// ─── 内部 helper ─────────────────────────────────────────────────────────────

fn set_password(user: &str, password: &str) -> Result<(), UserMgmtError> {
    use std::io::Write as _;
    let mut child = Command::new("chpasswd")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| UserMgmtError::CommandFailed(format!("chpasswd spawn: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(format!("{user}:{password}\n").as_bytes())
            .map_err(|e| UserMgmtError::CommandFailed(format!("chpasswd stdin: {e}")))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| UserMgmtError::CommandFailed(format!("chpasswd wait: {e}")))?;
    if !output.status.success() {
        return Err(UserMgmtError::CommandFailed(format!(
            "chpasswd exited {:?}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

fn run_command(cmd: &mut Command, tool_name: &str) -> Result<(), UserMgmtError> {
    let output = cmd
        .output()
        .map_err(|e| UserMgmtError::CommandFailed(format!("{tool_name}: {e}")))?;
    if !output.status.success() {
        return Err(UserMgmtError::CommandFailed(format!(
            "{tool_name} exited {:?}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_PASSWD: &str = r#"root:x:0:0:root:/root:/bin/bash
daemon:x:1:1:daemon:/usr/sbin:/usr/sbin/nologin
agentx:x:1000:1000:AgentOS X:/home/agentx:/bin/bash
alice:x:1001:1001:Alice Smith:/home/alice:/bin/bash
bob:x:1002:1002::/home/bob:/bin/zsh
nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin
"#;

    const SAMPLE_GROUP: &str = r#"root:x:0:
daemon:x:1:
agentx:x:1000:
sudo:x:27:agentx,alice
video:x:44:agentx,alice,bob
seat:x:993:agentx
"#;

    // ── 名称校验 ───────────────────────────────────────────────────────────────

    #[test]
    fn valid_names_accepted() {
        assert!(is_valid_name("alice"));
        assert!(is_valid_name("_system"));
        assert!(is_valid_name("a_b-c"));
        assert!(is_valid_name("agentx"));
    }

    #[test]
    fn invalid_names_rejected() {
        assert!(!is_valid_name(""));
        assert!(!is_valid_name("Alice")); // 大写
        assert!(!is_valid_name("1alice")); // 数字开头
        assert!(!is_valid_name("-alice")); // - 开头
        assert!(!is_valid_name("alice!")); // 非法字符
        assert!(!is_valid_name(&"a".repeat(33))); // 过长
        // 注意：root 在语法上是合法名（匹配 [a-z_][a-z0-9_-]*），create_user 会
        // 通过 UserExists 阻止重建 root，name 校验本身不拒绝它。
    }

    // ── /etc/passwd 解析 ───────────────────────────────────────────────────────

    #[test]
    fn parse_passwd_extracts_all_fields() {
        let users = parse_passwd(SAMPLE_PASSWD);
        assert_eq!(users.len(), 6);
        let root = users.iter().find(|u| u.name == "root").unwrap();
        assert_eq!(root.uid, 0);
        assert_eq!(root.gid, 0);
        assert_eq!(root.home, "/root");
        assert_eq!(root.shell, "/bin/bash");
        let alice = users.iter().find(|u| u.name == "alice").unwrap();
        assert_eq!(alice.uid, 1001);
        assert_eq!(alice.gecos, "Alice Smith");
    }

    #[test]
    fn parse_passwd_skips_malformed_lines() {
        let bad = "root:x:0:0:root:/root:/bin/bash\nbadline\n# comment\n";
        let users = parse_passwd(bad);
        assert_eq!(users.len(), 1);
    }

    #[test]
    fn list_users_filters_system_and_nobody() {
        // 模拟 list_users 的过滤逻辑
        let all = parse_passwd(SAMPLE_PASSWD);
        let filtered: Vec<_> = all
            .into_iter()
            .filter(|u| u.uid >= 1000 && u.uid != 65534)
            .collect();
        assert_eq!(filtered.len(), 3); // agentx, alice, bob
        assert!(filtered.iter().any(|u| u.name == "agentx"));
        assert!(filtered.iter().any(|u| u.name == "alice"));
        assert!(filtered.iter().any(|u| u.name == "bob"));
        assert!(!filtered.iter().any(|u| u.name == "root"));
        assert!(!filtered.iter().any(|u| u.name == "nobody"));
    }

    // ── /etc/group 解析 ───────────────────────────────────────────────────────

    #[test]
    fn parse_group_extracts_members() {
        let groups = parse_group(SAMPLE_GROUP);
        assert_eq!(groups.len(), 6);
        let sudo = groups.iter().find(|g| g.name == "sudo").unwrap();
        assert_eq!(sudo.gid, 27);
        assert_eq!(sudo.members, vec!["agentx", "alice"]);
        let video = groups.iter().find(|g| g.name == "video").unwrap();
        assert_eq!(video.members.len(), 3);
    }

    #[test]
    fn parse_group_empty_members() {
        let groups = parse_group(SAMPLE_GROUP);
        let root = groups.iter().find(|g| g.name == "root").unwrap();
        assert!(root.members.is_empty());
    }

    #[test]
    fn parse_group_skips_malformed() {
        let bad = "sudo:x:27:agentx\nbadline\n#comment\n";
        let groups = parse_group(bad);
        assert_eq!(groups.len(), 1);
    }

    // ── CreateUserRequest 校验 ─────────────────────────────────────────────────

    #[test]
    fn create_user_request_validates_name() {
        let req = CreateUserRequest {
            username: "Alice".to_string(), // 大写非法
            uid: None,
            primary_group: None,
            supplementary_groups: vec![],
            shell: None,
            home: None,
            comment: None,
            password: None,
        };
        assert!(matches!(
            validate_create_request(&req),
            Err(UserMgmtError::InvalidName(_))
        ));
    }

    #[test]
    fn create_user_request_validates_uid_range() {
        let req = CreateUserRequest {
            username: "alice".to_string(),
            uid: Some(0), // root UID 非法
            primary_group: None,
            supplementary_groups: vec![],
            shell: None,
            home: None,
            comment: None,
            password: None,
        };
        assert!(matches!(
            validate_create_request(&req),
            Err(UserMgmtError::InvalidUid(0))
        ));
    }

    #[test]
    fn create_user_request_accepts_valid() {
        let req = CreateUserRequest {
            username: "alice".to_string(),
            uid: Some(1001),
            primary_group: None,
            supplementary_groups: vec!["video".to_string()],
            shell: Some("/bin/zsh".to_string()),
            home: None,
            comment: Some("Alice Smith".to_string()),
            password: Some("secret".to_string()),
        };
        assert!(validate_create_request(&req).is_ok());
    }

    // 辅助：在不真调 useradd 的情况下校验请求参数
    fn validate_create_request(req: &CreateUserRequest) -> Result<(), UserMgmtError> {
        if !is_valid_name(&req.username) {
            return Err(UserMgmtError::InvalidName(req.username.clone()));
        }
        if let Some(uid) = req.uid {
            if !(1000..=59999).contains(&uid) {
                return Err(UserMgmtError::InvalidUid(uid));
            }
        }
        Ok(())
    }
}
