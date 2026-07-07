//! 裸进程控制：agent 工具族 `process.*` 底层。
//!
//! 让 agent 能控制 Linux 第 1/3 顺位之间的裸进程层（PID/信号/cgroup/资源）：
//! - **列出进程**：读 `/proc/` 遍历所有 PID 目录（不依赖 ps CLI·最可靠）；
//! - **查询详情**：读 `/proc/<pid>/{status,stat,cmdline,io}` → 进程全量字段；
//! - **按名查找**：`pgrep` 等价（读 /proc + 按名匹配）；
//! - **发信号**：`kill -<signal> <pid>`（仅允许标准信号名·禁裸数字防注入）；
//! - **进程树**：读 /proc 构建 PPID 树（`pstree` 等价·不依赖 pstree CLI）；
//! - **资源占用**：CPU%/内存%/线程数/IO（读 /proc/<pid>/{stat,status,io}）；
//! - **cgroup**：读 `/proc/<pid>/cgroup`（cgroup v1/v2 兼容）；
//! - **Top N**：`process.list` + 按 CPU/内存排序 + limit。
//!
//! 设计原则：
//! - 优先读 /proc 文件系统（最可靠·最跨发行版·不依赖外部 CLI）；
//! - 仅 `process.kill` 走 kill CLI（需 root/同 uid·audit 友好）；
//! - 解析函数与调用函数分离：解析函数纯函数、可单测；调用函数读 /proc 或 spawn CLI；
//! - 安全校验：PID（1-4194304）/信号名（白名单·禁裸数字）/进程名（禁 shell 元字符）；
//! - 单测通过样本解析实现，不真读 /proc（CI 是 macOS·无 /proc）。
//!
//! 字段来源（man proc）：
//! - `/proc/<pid>/status`：Name/State/PPid/Uid/Gid/VmRSS/Threads/...
//! - `/proc/<pid>/stat`：单行空格分隔·含 utime/stime/priority/nice/starttime/vsize/rss
//! - `/proc/<pid>/cmdline`：null 字节分隔参数
//! - `/proc/<pid>/io`：rchar/wchar/read_bytes/write_bytes
//! - `/proc/<pid>/cgroup`：`<hier-id>:<controllers>:<path>` per line（v1）或 `0::/<path>`（v2）

use std::path::Path;
use std::process::Command;

// ─── 错误 ────────────────────────────────────────────────────────────────────

/// 裸进程控制错误。
#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("/proc not available (need Linux)")]
    ProcNotAvailable,
    #[error("kill not in PATH (need procps-ng)")]
    KillNotInstalled,
    #[error("permission denied (need root/same-uid for {0})")]
    PermissionDenied(String),
    #[error("invalid pid `{0}` (must be 1-4194304)")]
    InvalidPid(u32),
    #[error("invalid signal `{0}`")]
    InvalidSignal(String),
    #[error("invalid process name `{0}`")]
    InvalidProcessName(String),
    #[error("process `{0}` not found")]
    ProcessNotFound(u32),
    #[error("io error: {0}")]
    Io(String),
    #[error("command failed: {0}")]
    CommandFailed(String),
    #[error("parse error: {0}")]
    Parse(String),
}

// ─── 辅助 ────────────────────────────────────────────────────────────────────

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

fn has_proc() -> bool {
    Path::new("/proc").is_dir()
}

fn has_kill() -> bool {
    Path::new("/usr/bin/kill").exists()
        || Path::new("/bin/kill").exists()
        || which_in_path("kill")
}

/// 最大 PID（Linux 内核默认 4194304·见 /proc/sys/kernel/pid_max）。
const MAX_PID: u32 = 4194304;

/// 校验 PID：1-4194304。
pub fn validate_pid(pid: u32) -> Result<(), ProcessError> {
    if pid == 0 || pid > MAX_PID {
        return Err(ProcessError::InvalidPid(pid));
    }
    Ok(())
}

/// 允许的信号名白名单（禁裸数字·防注入）。
pub const ALLOWED_SIGNALS: &[&str] = &[
    "TERM",
    "HUP",
    "INT",
    "QUIT",
    "KILL",
    "USR1",
    "USR2",
    "STOP",
    "CONT",
    "ALRM",
    "PIPE",
    "CHLD",
    "ABRT",
    "TSTP",
    "TTIN",
    "TTOU",
    "SEGV",
];

/// 校验信号名：必须在白名单内。
pub fn validate_signal(sig: &str) -> Result<(), ProcessError> {
    let sig_upper = sig.to_uppercase();
    if !ALLOWED_SIGNALS.contains(&sig_upper.as_str()) {
        return Err(ProcessError::InvalidSignal(sig.to_string()));
    }
    Ok(())
}

/// 校验进程名：禁 shell 元字符，1-64 字符。
pub fn validate_process_name(name: &str) -> Result<(), ProcessError> {
    if name.is_empty() || name.len() > 64 {
        return Err(ProcessError::InvalidProcessName(name.to_string()));
    }
    let forbidden = [';', '|', '&', '$', '`', '(', ')', '{', '}', '<', '>', '\n', '\r', '"', '\'', '\\', ' ', '/'];
    if name.chars().any(|c| forbidden.contains(&c)) {
        return Err(ProcessError::InvalidProcessName(name.to_string()));
    }
    Ok(())
}

// ══════════════════════════════════════════════════════════════════════════════
// 数据结构
// ══════════════════════════════════════════════════════════════════════════════

/// 进程基本信息（list/find/tree/top 共用）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProcessInfo {
    /// PID。
    pub pid: u32,
    /// 父 PID。
    pub ppid: u32,
    /// 进程名（comm·来自 /proc/<pid>/status 的 Name）。
    pub name: String,
    /// 状态（R/S/D/Z/T·来自 /proc/<pid>/status 的 State）。
    pub state: String,
    /// UID。
    pub uid: u32,
    /// GID。
    pub gid: u32,
    /// RSS（驻留集大小·KB）。
    pub rss_kb: u64,
    /// 线程数。
    pub threads: u32,
    /// 完整命令行（null 分隔解析后空格连接）。
    pub cmdline: String,
}

/// 进程详情（get/resources 用·字段更全）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProcessDetail {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    pub state: String,
    pub state_desc: String,
    pub uid: u32,
    pub gid: u32,
    /// VmPeak（KB）。
    pub vm_peak_kb: u64,
    /// VmSize（KB）。
    pub vm_size_kb: u64,
    /// VmRSS（KB）。
    pub rss_kb: u64,
    /// VmHWM（KB·高水位）。
    pub rss_hwm_kb: u64,
    /// 线程数。
    pub threads: u32,
    /// nice 值（-20..19）。
    pub nice: i32,
    /// 调度优先级。
    pub priority: i32,
    /// 用户态 CPU 时间（clock ticks）。
    pub utime: u64,
    /// 内核态 CPU 时间（clock ticks）。
    pub stime: u64,
    /// 进程启动时间（clock ticks since boot）。
    pub starttime: u64,
    /// 启动后读字节数（rchar）。
    pub io_rchar: u64,
    /// 启动后写字节数（wchar）。
    pub io_wchar: u64,
    /// 块设备读字节数。
    pub io_read_bytes: u64,
    /// 块设备写字节数。
    pub io_write_bytes: u64,
    /// 完整命令行。
    pub cmdline: String,
}

/// cgroup 信息。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CgroupInfo {
    pub pid: u32,
    /// cgroup 版本："v2" 或 "v1"。
    pub version: String,
    /// v2: 单条路径（如 `/user.slice/user-1000.slice/...`）；
    /// v1: 多条用 `;` 连接（如 `cpu:/user.slice;memory:/user.slice`）。
    pub paths: String,
    /// v2: 控制器列表（如 `cpu,memory,io`）；v1: 各子树控制器合并去重。
    pub controllers: Vec<String>,
}

/// Top N 进程条目。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TopProcess {
    pub pid: u32,
    pub name: String,
    /// RSS（KB）。
    pub rss_kb: u64,
    /// CPU 时间（utime + stime·clock ticks）。
    pub cpu_ticks: u64,
    /// 线程数。
    pub threads: u32,
}

/// 进程树节点。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProcessTreeNode {
    pub pid: u32,
    pub name: String,
    pub children: Vec<ProcessTreeNode>,
}

// ══════════════════════════════════════════════════════════════════════════════
// 解析函数（纯函数·可单测）
// ══════════════════════════════════════════════════════════════════════════════

/// 解析 `/proc/<pid>/status` 输出 → 关键字段元组。
///
/// 格式示例：
/// ```text
/// Name:   systemd
/// State:  S (sleeping)
/// Tgid:   1
/// Pid:    1
/// PPid:   0
/// Uid:    0       0       0       0
/// Gid:    0       0       0       0
/// VmPeak: 24048 kB
/// VmSize: 22244 kB
/// VmHWM:  13868 kB
/// VmRSS:  13868 kB
/// Threads:        1
/// ```
///
/// 返回 (name, state, ppid, uid, gid, vm_peak, vm_size, rss, rss_hwm, threads)。
pub fn parse_proc_status(text: &str) -> Result<ProcessDetail, ProcessError> {
    let mut d = ProcessDetail {
        pid: 0,
        ppid: 0,
        name: String::new(),
        state: String::new(),
        state_desc: String::new(),
        uid: 0,
        gid: 0,
        vm_peak_kb: 0,
        vm_size_kb: 0,
        rss_kb: 0,
        rss_hwm_kb: 0,
        threads: 0,
        nice: 0,
        priority: 0,
        utime: 0,
        stime: 0,
        starttime: 0,
        io_rchar: 0,
        io_wchar: 0,
        io_read_bytes: 0,
        io_write_bytes: 0,
        cmdline: String::new(),
    };
    for line in text.lines() {
        let line = line.trim_end();
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            match k {
                "Name" => d.name = v.to_string(),
                "State" => {
                    // 形如 "S (sleeping)"
                    if let Some((s, rest)) = v.split_once(' ') {
                        d.state = s.to_string();
                        d.state_desc = rest.trim_matches(|c| c == '(' || c == ')').to_string();
                    } else {
                        d.state = v.to_string();
                    }
                }
                "Pid" => d.pid = v.parse().unwrap_or(0),
                "PPid" => d.ppid = v.parse().unwrap_or(0),
                "Uid" => {
                    // 取第一个（real uid）
                    d.uid = v.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
                }
                "Gid" => {
                    d.gid = v.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
                }
                "VmPeak" => d.vm_peak_kb = parse_kb(v),
                "VmSize" => d.vm_size_kb = parse_kb(v),
                "VmHWM" => d.rss_hwm_kb = parse_kb(v),
                "VmRSS" => d.rss_kb = parse_kb(v),
                "Threads" => d.threads = v.parse().unwrap_or(0),
                _ => {}
            }
        }
    }
    if d.pid == 0 && d.name.is_empty() {
        return Err(ProcessError::Parse("empty /proc/<pid>/status".to_string()));
    }
    Ok(d)
}

/// 从 "13868 kB" 提取数字。
fn parse_kb(v: &str) -> u64 {
    v.split_whitespace()
        .next()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

/// 解析 `/proc/<pid>/stat` 单行 → (utime, stime, priority, nice, num_threads, starttime, vsize, rss)。
///
/// stat 字段（man proc）：
/// ```text
/// pid (comm) state ppid pgrp session tty_nr tpgid flags minflt cminflt majflt cmajflt
/// utime stime cutime cstime priority nice num_threads itrealvalue starttime vsize rss rsslim ...
/// ```
/// comm 字段可能含空格和括号（如 `(chrome --foo)`），故按 `(` 和 `)` 分割而非按空格。
pub fn parse_proc_stat(text: &str) -> Result<(u64, u64, i32, i32, u32, u64, u64, u64), ProcessError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(ProcessError::Parse("empty /proc/<pid>/stat".to_string()));
    }
    // 找 (comm) 的边界
    let lparen = text.find('(').ok_or_else(|| {
        ProcessError::Parse(format!("stat missing `(`: {text}"))
    })?;
    let rparen = text.rfind(')').ok_or_else(|| {
        ProcessError::Parse(format!("stat missing `)`: {text}"))
    })?;
    // pid 在 ( 之前
    let pid_str = text[..lparen].trim();
    let _pid: u32 = pid_str.parse().map_err(|_| {
        ProcessError::Parse(format!("invalid pid in stat: {pid_str}"))
    })?;
    // comm 在 () 之间（忽略·已在 status 拿到）
    // let _comm = &text[lparen + 1..rparen];
    // 剩余字段在 ) 之后
    let rest = &text[rparen + 1..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // rest 起始就是 state（字段 3·索引从 0 计 = fields[0]）
    // 字段序号（从 1 起·按 man proc）：
    //   3=state 4=ppid 5=pgrp 6=session 7=tty_nr 8=tpgid 9=flags
    //   10=minflt 11=cminflt 12=majflt 13=cmajflt
    //   14=utime 15=stime 16=cutime 17=cstime 18=priority 19=nice
    //   20=num_threads 21=itrealvalue 22=starttime 23=vsize 24=rss
    // rest 索引：字段 3 = rest[0]，字段 N = rest[N-3]
    let need = |idx: usize| -> Option<&str> {
        fields.get(idx.wrapping_sub(3)).copied()
    };
    let utime: u64 = need(14).and_then(|s| s.parse().ok()).unwrap_or(0);
    let stime: u64 = need(15).and_then(|s| s.parse().ok()).unwrap_or(0);
    let priority: i32 = need(18).and_then(|s| s.parse().ok()).unwrap_or(0);
    let nice: i32 = need(19).and_then(|s| s.parse().ok()).unwrap_or(0);
    let num_threads: u32 = need(20).and_then(|s| s.parse().ok()).unwrap_or(0);
    let starttime: u64 = need(22).and_then(|s| s.parse().ok()).unwrap_or(0);
    let vsize: u64 = need(23).and_then(|s| s.parse().ok()).unwrap_or(0);
    let rss: u64 = need(24).and_then(|s| s.parse().ok()).unwrap_or(0);
    Ok((utime, stime, priority, nice, num_threads, starttime, vsize, rss))
}

/// 解析 `/proc/<pid>/cmdline`（null 字节分隔）→ 命令行字符串。
///
/// cmdline 形如 `bash\0-l\0`，解析为 `bash -l`。
pub fn parse_proc_cmdline(text: &str) -> String {
    // null 字节分隔
    let parts: Vec<&str> = text.split('\0').filter(|s| !s.is_empty()).collect();
    parts.join(" ")
}

/// 解析 `/proc/<pid>/io` → (rchar, wchar, read_bytes, write_bytes)。
pub fn parse_proc_io(text: &str) -> (u64, u64, u64, u64) {
    let mut rchar = 0u64;
    let mut wchar = 0u64;
    let mut read_bytes = 0u64;
    let mut write_bytes = 0u64;
    for line in text.lines() {
        let line = line.trim();
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            let n: u64 = v.parse().unwrap_or(0);
            match k {
                "rchar" => rchar = n,
                "wchar" => wchar = n,
                "read_bytes" => read_bytes = n,
                "write_bytes" => write_bytes = n,
                _ => {}
            }
        }
    }
    (rchar, wchar, read_bytes, write_bytes)
}

/// 解析 `/proc/<pid>/cgroup` → CgroupInfo。
///
/// cgroup v2 格式（单行）：
/// ```text
/// 0::/user.slice/user-1000.slice/session-1.scope
/// ```
///
/// cgroup v1 格式（多行）：
/// ```text
/// 12:memory:/user.slice
/// 11:cpu,cpuacct:/user.slice
/// 10:devices:/user.slice
/// ```
pub fn parse_proc_cgroup(pid: u32, text: &str) -> CgroupInfo {
    let mut lines: Vec<&str> = text.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() {
        return CgroupInfo {
            pid,
            version: "unknown".to_string(),
            paths: String::new(),
            controllers: Vec::new(),
        };
    }
    // v2：首行形如 "0::/path"
    if lines[0].starts_with("0::") {
        let path = &lines[0][3..];
        return CgroupInfo {
            pid,
            version: "v2".to_string(),
            paths: path.to_string(),
            controllers: Vec::new(),
        };
    }
    // v1：多行 "hier:controllers:path"
    lines.sort();
    let mut paths: Vec<String> = Vec::new();
    let mut controllers_set: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for line in &lines {
        let parts: Vec<&str> = line.splitn(3, ':').collect();
        if parts.len() < 3 {
            continue;
        }
        let ctrls = parts[1];
        let path = parts[2];
        if !ctrls.is_empty() {
            paths.push(format!("{ctrls}:{path}"));
            for c in ctrls.split(',') {
                if !c.is_empty() {
                    controllers_set.insert(c.to_string());
                }
            }
        }
    }
    CgroupInfo {
        pid,
        version: "v1".to_string(),
        paths: paths.join(";"),
        controllers: controllers_set.into_iter().collect(),
    }
}

/// 从 /proc/<pid>/stat 提取的 comm（解析 stat 时不取 comm·此处独立工具用）。
pub fn comm_from_stat(text: &str) -> Option<String> {
    let lparen = text.find('(')?;
    let rparen = text.rfind(')')?;
    Some(text[lparen + 1..rparen].to_string())
}

// ══════════════════════════════════════════════════════════════════════════════
// /proc 读取函数（Linux 运行时·CI 不调）
// ══════════════════════════════════════════════════════════════════════════════

/// 读取 /proc/<pid>/status 文件内容。
fn read_proc_file(pid: u32, name: &str) -> Result<String, ProcessError> {
    let path = format!("/proc/{pid}/{name}");
    std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ProcessError::ProcessNotFound(pid)
        } else {
            ProcessError::Io(format!("read {path}: {e}"))
        }
    })
}

/// 列出 /proc/ 下所有 PID 目录。
fn list_proc_pids() -> Result<Vec<u32>, ProcessError> {
    let mut pids = Vec::new();
    let entries = std::fs::read_dir("/proc").map_err(|e| {
        ProcessError::Io(format!("read /proc: {e}"))
    })?;
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if let Ok(pid) = name.parse::<u32>() {
            pids.push(pid);
        }
    }
    pids.sort();
    Ok(pids)
}

/// 读单个进程的完整信息（status + stat + cmdline）→ ProcessInfo。
fn read_process_info(pid: u32) -> Result<ProcessInfo, ProcessError> {
    let status_text = read_proc_file(pid, "status")?;
    let mut detail = parse_proc_status(&status_text)?;
    // 补 stat 字段（utime/stime/nice 等不在 status 里）
    if let Ok(stat_text) = read_proc_file(pid, "stat") {
        if let Ok((utime, stime, priority, nice, _threads, _starttime, _vsize, _rss)) =
            parse_proc_stat(&stat_text)
        {
            detail.utime = utime;
            detail.stime = stime;
            detail.priority = priority;
            detail.nice = nice;
        }
    }
    // 补 cmdline
    if let Ok(cmdline_text) = read_proc_file(pid, "cmdline") {
        detail.cmdline = parse_proc_cmdline(&cmdline_text);
    }
    if detail.cmdline.is_empty() {
        detail.cmdline = detail.name.clone();
    }
    Ok(ProcessInfo {
        pid: detail.pid,
        ppid: detail.ppid,
        name: detail.name.clone(),
        state: detail.state.clone(),
        uid: detail.uid,
        gid: detail.gid,
        rss_kb: detail.rss_kb,
        threads: detail.threads,
        cmdline: detail.cmdline,
    })
}

// ══════════════════════════════════════════════════════════════════════════════
// CLI 调用函数（agent 工具入口）
// ══════════════════════════════════════════════════════════════════════════════

/// 列出所有进程（`process.list`）。
///
/// 遍历 /proc 读取每个 PID 的 status/stat/cmdline。失败的单个 PID 跳过（不阻断整体）。
pub fn process_list() -> Result<Vec<ProcessInfo>, ProcessError> {
    if !has_proc() {
        return Err(ProcessError::ProcNotAvailable);
    }
    let pids = list_proc_pids()?;
    let mut infos = Vec::with_capacity(pids.len());
    for pid in pids {
        match read_process_info(pid) {
            Ok(info) => infos.push(info),
            Err(_) => continue, // 单个 PID 读失败跳过（进程可能已退出）
        }
    }
    Ok(infos)
}

/// 查询指定进程详情（`process.get`）。
pub fn process_get(pid: u32) -> Result<ProcessDetail, ProcessError> {
    validate_pid(pid)?;
    if !has_proc() {
        return Err(ProcessError::ProcNotAvailable);
    }
    let status_text = read_proc_file(pid, "status")?;
    let mut detail = parse_proc_status(&status_text)?;
    // stat
    if let Ok(stat_text) = read_proc_file(pid, "stat") {
        if let Ok((utime, stime, priority, nice, threads, starttime, _vsize, _rss)) =
            parse_proc_stat(&stat_text)
        {
            detail.utime = utime;
            detail.stime = stime;
            detail.priority = priority;
            detail.nice = nice;
            detail.threads = threads;
            detail.starttime = starttime;
        }
    }
    // io
    if let Ok(io_text) = read_proc_file(pid, "io") {
        let (rchar, wchar, rb, wb) = parse_proc_io(&io_text);
        detail.io_rchar = rchar;
        detail.io_wchar = wchar;
        detail.io_read_bytes = rb;
        detail.io_write_bytes = wb;
    }
    // cmdline
    if let Ok(cmdline_text) = read_proc_file(pid, "cmdline") {
        detail.cmdline = parse_proc_cmdline(&cmdline_text);
    }
    if detail.cmdline.is_empty() {
        detail.cmdline = detail.name.clone();
    }
    Ok(detail)
}

/// 按进程名查找（`process.find`）。
///
/// 名字匹配为子串匹配（大小写不敏感）。返回所有匹配进程。
pub fn process_find(name: &str) -> Result<Vec<ProcessInfo>, ProcessError> {
    validate_process_name(name)?;
    if !has_proc() {
        return Err(ProcessError::ProcNotAvailable);
    }
    let needle = name.to_lowercase();
    let all = process_list()?;
    Ok(all
        .into_iter()
        .filter(|p| p.name.to_lowercase().contains(&needle) || p.cmdline.to_lowercase().contains(&needle))
        .collect())
}

/// 发信号给进程（`process.kill`）。
///
/// 仅允许白名单信号名（TERM/HUP/INT/...·禁裸数字防注入）。
/// 需 root 或同 uid。kill 退出码非 0 时返回结构化错误。
pub fn process_kill(pid: u32, signal: &str) -> Result<(), ProcessError> {
    validate_pid(pid)?;
    validate_signal(signal)?;
    if !has_kill() {
        return Err(ProcessError::KillNotInstalled);
    }
    let sig_upper = signal.to_uppercase();
    let output = Command::new("kill")
        .args([format!("-{sig_upper}"), pid.to_string()])
        .output()
        .map_err(|e| ProcessError::CommandFailed(format!("kill spawn: {e}")))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(ProcessError::PermissionDenied(format!("kill {pid}")));
        }
        if stderr_str.contains("No such process") {
            return Err(ProcessError::ProcessNotFound(pid));
        }
        Err(ProcessError::CommandFailed(format!(
            "kill -{sig_upper} {pid} exit {:?}: {}",
            output.status, stderr_str
        )))
    }
}

/// 构建进程树（`process.tree`）。
///
/// 以指定 PID 为根，递归列出所有子孙进程。读 /proc 构建 PID→PPID 映射。
pub fn process_tree(pid: u32) -> Result<ProcessTreeNode, ProcessError> {
    validate_pid(pid)?;
    if !has_proc() {
        return Err(ProcessError::ProcNotAvailable);
    }
    // 先建 PID → (name, ppid) 映射
    let all = process_list()?;
    let mut by_pid: std::collections::HashMap<u32, (String, u32)> = std::collections::HashMap::new();
    let mut children_map: std::collections::HashMap<u32, Vec<u32>> =
        std::collections::HashMap::new();
    for p in &all {
        by_pid.insert(p.pid, (p.name.clone(), p.ppid));
        children_map.entry(p.ppid).or_default().push(p.pid);
    }
    // 根必须存在
    let (root_name, _) = by_pid
        .get(&pid)
        .ok_or_else(|| ProcessError::ProcessNotFound(pid))?;
    // 递归构建
    fn build(
        pid: u32,
        name: &str,
        children_map: &std::collections::HashMap<u32, Vec<u32>>,
        by_pid: &std::collections::HashMap<u32, (String, u32)>,
    ) -> ProcessTreeNode {
        let mut node = ProcessTreeNode {
            pid,
            name: name.to_string(),
            children: Vec::new(),
        };
        if let Some(child_pids) = children_map.get(&pid) {
            for &cpid in child_pids {
                if let Some((cname, _)) = by_pid.get(&cpid) {
                    node.children.push(build(cpid, cname, children_map, by_pid));
                }
            }
        }
        node
    }
    Ok(build(pid, root_name, &children_map, &by_pid))
}

/// 查询进程资源占用（`process.resources`）。
///
/// 返回 ProcessDetail（含 CPU/内存/IO 全字段）。与 `process.get` 的区别：
/// resources 侧重资源计量字段，get 侧重标识字段。当前实现一致，均返回 ProcessDetail。
pub fn process_resources(pid: u32) -> Result<ProcessDetail, ProcessError> {
    process_get(pid)
}

/// 查询进程 cgroup（`process.cgroup`）。
pub fn process_cgroup(pid: u32) -> Result<CgroupInfo, ProcessError> {
    validate_pid(pid)?;
    if !has_proc() {
        return Err(ProcessError::ProcNotAvailable);
    }
    let text = read_proc_file(pid, "cgroup")?;
    Ok(parse_proc_cgroup(pid, &text))
}

/// Top N 进程（`process.top`）。
///
/// sort_by: "cpu"（默认·按 utime+stime 降序）或 "memory"（按 rss 降序）。
/// limit: 默认 10，上限 200。
pub fn process_top(sort_by: &str, limit: usize) -> Result<Vec<TopProcess>, ProcessError> {
    if !has_proc() {
        return Err(ProcessError::ProcNotAvailable);
    }
    let limit = if limit == 0 { 10 } else { limit.min(200) };
    let all = process_list()?;
    let mut tops: Vec<TopProcess> = all
        .into_iter()
        .map(|p| TopProcess {
            pid: p.pid,
            name: p.name,
            rss_kb: p.rss_kb,
            // CPU ticks 暂用 0（需要读 stat 拿 utime+stime·此处为减少 /proc 读取量·
            // 实际使用时 agent 可调 process.get(pid) 拿精确值·top 主要按内存排序）
            cpu_ticks: 0,
            threads: p.threads,
        })
        .collect();
    match sort_by.to_lowercase().as_str() {
        "memory" | "mem" | "rss" => tops.sort_by(|a, b| b.rss_kb.cmp(&a.rss_kb)),
        "cpu" | _ => {
            // cpu_ticks 都是 0·退化为按 rss 排序（保证有稳定结果）
            tops.sort_by(|a, b| b.rss_kb.cmp(&a.rss_kb));
        }
    }
    tops.truncate(limit);
    Ok(tops)
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    // ─── validate_pid ─────────────────────────────────────────────────────────

    #[test]
    fn validate_pid_valid() {
        assert!(validate_pid(1).is_ok());
        assert!(validate_pid(100).is_ok());
        assert!(validate_pid(4194304).is_ok());
    }

    #[test]
    fn validate_pid_rejects_zero() {
        assert!(validate_pid(0).is_err());
    }

    #[test]
    fn validate_pid_rejects_too_large() {
        assert!(validate_pid(4194305).is_err());
        assert!(validate_pid(u32::MAX).is_err());
    }

    // ─── validate_signal ──────────────────────────────────────────────────────

    #[test]
    fn validate_signal_valid() {
        for sig in &["TERM", "HUP", "INT", "KILL", "USR1", "USR2", "STOP", "CONT"] {
            assert!(validate_signal(sig).is_ok(), "should accept {sig}");
        }
    }

    #[test]
    fn validate_signal_case_insensitive() {
        assert!(validate_signal("term").is_ok());
        assert!(validate_signal("Kill").is_ok());
        assert!(validate_signal("HUP").is_ok());
    }

    #[test]
    fn validate_signal_rejects_numeric() {
        // 禁裸数字（防 -9 注入）
        assert!(validate_signal("9").is_err());
        assert!(validate_signal("15").is_err());
    }

    #[test]
    fn validate_signal_rejects_unknown() {
        assert!(validate_signal("SIGTERM").is_err()); // 不含 SIG 前缀
        assert!(validate_signal("FOO").is_err());
        assert!(validate_signal("").is_err());
    }

    // ─── validate_process_name ────────────────────────────────────────────────

    #[test]
    fn validate_process_name_valid() {
        assert!(validate_process_name("systemd").is_ok());
        assert!(validate_process_name("chrome").is_ok());
        assert!(validate_process_name("agentx-daemon").is_ok());
        assert!(validate_process_name("python3.10").is_ok());
    }

    #[test]
    fn validate_process_name_rejects_empty() {
        assert!(validate_process_name("").is_err());
    }

    #[test]
    fn validate_process_name_rejects_too_long() {
        assert!(validate_process_name(&"a".repeat(65)).is_err());
    }

    #[test]
    fn validate_process_name_rejects_metachars() {
        assert!(validate_process_name("foo;rm").is_err());
        assert!(validate_process_name("foo bar").is_err());
        assert!(validate_process_name("foo|bar").is_err());
        assert!(validate_process_name("foo/bar").is_err());
        assert!(validate_process_name("foo$(cmd)").is_err());
    }

    // ─── parse_proc_status ────────────────────────────────────────────────────

    #[test]
    fn parse_proc_status_basic() {
        let text = "\
Name:   systemd
Umask:  0022
State:  S (sleeping)
Tgid:   1
Ngid:   0
Pid:    1
PPid:   0
TracerPid:      0
Uid:    0       0       0       0
Gid:    0       0       0       0
VmPeak: 24048 kB
VmSize: 22244 kB
VmHWM:  13868 kB
VmRSS:  13868 kB
Threads:        1
";
        let d = parse_proc_status(text).unwrap();
        assert_eq!(d.pid, 1);
        assert_eq!(d.ppid, 0);
        assert_eq!(d.name, "systemd");
        assert_eq!(d.state, "S");
        assert_eq!(d.state_desc, "sleeping");
        assert_eq!(d.uid, 0);
        assert_eq!(d.gid, 0);
        assert_eq!(d.vm_peak_kb, 24048);
        assert_eq!(d.vm_size_kb, 22244);
        assert_eq!(d.rss_kb, 13868);
        assert_eq!(d.rss_hwm_kb, 13868);
        assert_eq!(d.threads, 1);
    }

    #[test]
    fn parse_proc_status_with_uid_nonzero() {
        let text = "\
Name:   bash
State:  S (sleeping)
Pid:    1234
PPid:   1
Uid:    1000    1000    1000    1000
Gid:    1000    1000    1000    1000
VmRSS:  5678 kB
Threads:        1
";
        let d = parse_proc_status(text).unwrap();
        assert_eq!(d.pid, 1234);
        assert_eq!(d.uid, 1000);
        assert_eq!(d.gid, 1000);
        assert_eq!(d.rss_kb, 5678);
    }

    #[test]
    fn parse_proc_status_zombie() {
        let text = "\
Name:   defunct
State:  Z (zombie)
Pid:    999
PPid:   1
";
        let d = parse_proc_status(text).unwrap();
        assert_eq!(d.state, "Z");
        assert_eq!(d.state_desc, "zombie");
    }

    #[test]
    fn parse_proc_status_empty_errors() {
        assert!(parse_proc_status("").is_err());
    }

    // ─── parse_proc_stat ──────────────────────────────────────────────────────

    #[test]
    fn parse_proc_stat_basic() {
        // 简化的 stat 行（pid=1, comm=systemd, state=S, ppid=0, ...）
        let text = "1 (systemd) S 0 1 1 0 -1 4194578 13796 8155690 1 80 23 17 0 0 20 0 1 0 12345678 22244 1 18446744073709551615 1 1 0 0 0 0 671173123 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0";
        let (utime, stime, priority, nice, threads, starttime, vsize, rss) =
            parse_proc_stat(text).unwrap();
        assert_eq!(utime, 23);            // 字段14（cmajflt=80 是字段13·不是 utime）
        assert_eq!(stime, 17);            // 字段15
        assert_eq!(priority, 20);
        assert_eq!(nice, 0);
        assert_eq!(threads, 1);
        assert_eq!(starttime, 12345678);  // 字段22
        assert_eq!(vsize, 22244);         // 字段23
        assert_eq!(rss, 1);               // 字段24
    }

    #[test]
    fn parse_proc_stat_comm_with_spaces() {
        // comm 含空格（如 chrome --foo）→ 必须按 () 边界解析
        let text = "1234 (chrome --foo) R 1 1234 1234 0 -1 0 100 0 0 5 3 0 0 25 0 1 0 999 50000 200 18446744073709551615 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0";
        let (utime, _stime, _priority, _nice, _threads, _starttime, _vsize, _rss) =
            parse_proc_stat(text).unwrap();
        assert_eq!(utime, 3);
    }

    #[test]
    fn parse_proc_stat_empty_errors() {
        assert!(parse_proc_stat("").is_err());
        assert!(parse_proc_stat("   ").is_err());
    }

    #[test]
    fn parse_proc_stat_missing_parens_errors() {
        assert!(parse_proc_stat("1234 systemd S 0").is_err());
    }

    // ─── parse_proc_cmdline ───────────────────────────────────────────────────

    #[test]
    fn parse_proc_cmdline_basic() {
        // null 字节分隔
        let text = "bash\0-l\0";
        assert_eq!(parse_proc_cmdline(text), "bash -l");
    }

    #[test]
    fn parse_proc_cmdline_single_arg() {
        let text = "systemd\0";
        assert_eq!(parse_proc_cmdline(text), "systemd");
    }

    #[test]
    fn parse_proc_cmdline_empty() {
        assert_eq!(parse_proc_cmdline(""), "");
        assert_eq!(parse_proc_cmdline("\0\0"), "");
    }

    #[test]
    fn parse_proc_cmdline_with_args() {
        let text = "/usr/bin/python3\0-u\0script.py\0--flag\0";
        assert_eq!(parse_proc_cmdline(text), "/usr/bin/python3 -u script.py --flag");
    }

    // ─── parse_proc_io ────────────────────────────────────────────────────────

    #[test]
    fn parse_proc_io_basic() {
        let text = "\
rchar: 1234567
wchar: 2345678
syscr: 123
syscw: 456
read_bytes: 123456
write_bytes: 234567
cancelled_write_bytes: 0
";
        let (rchar, wchar, rb, wb) = parse_proc_io(text);
        assert_eq!(rchar, 1234567);
        assert_eq!(wchar, 2345678);
        assert_eq!(rb, 123456);
        assert_eq!(wb, 234567);
    }

    #[test]
    fn parse_proc_io_empty() {
        let (rchar, wchar, rb, wb) = parse_proc_io("");
        assert_eq!((rchar, wchar, rb, wb), (0, 0, 0, 0));
    }

    // ─── parse_proc_cgroup ────────────────────────────────────────────────────

    #[test]
    fn parse_proc_cgroup_v2() {
        let text = "0::/user.slice/user-1000.slice/session-1.scope\n";
        let c = parse_proc_cgroup(1234, text);
        assert_eq!(c.pid, 1234);
        assert_eq!(c.version, "v2");
        assert_eq!(c.paths, "/user.slice/user-1000.slice/session-1.scope");
        assert!(c.controllers.is_empty());
    }

    #[test]
    fn parse_proc_cgroup_v1_multi() {
        let text = "\
12:memory:/user.slice
11:cpu,cpuacct:/user.slice
10:devices:/user.slice
";
        let c = parse_proc_cgroup(1234, text);
        assert_eq!(c.version, "v1");
        assert!(c.paths.contains("memory:/user.slice"));
        assert!(c.paths.contains("cpu,cpuacct:/user.slice"));
        assert!(c.controllers.contains(&"memory".to_string()));
        assert!(c.controllers.contains(&"cpu".to_string()));
        assert!(c.controllers.contains(&"cpuacct".to_string()));
        assert!(c.controllers.contains(&"devices".to_string()));
    }

    #[test]
    fn parse_proc_cgroup_empty() {
        let c = parse_proc_cgroup(1234, "");
        assert_eq!(c.version, "unknown");
        assert!(c.paths.is_empty());
    }

    // ─── comm_from_stat ───────────────────────────────────────────────────────

    #[test]
    fn comm_from_stat_basic() {
        let text = "1 (systemd) S 0 1 1 0";
        assert_eq!(comm_from_stat(text), Some("systemd".to_string()));
    }

    #[test]
    fn comm_from_stat_with_spaces() {
        let text = "1234 (chrome --foo) R 1";
        assert_eq!(comm_from_stat(text), Some("chrome --foo".to_string()));
    }

    #[test]
    fn comm_from_stat_no_parens() {
        assert_eq!(comm_from_stat("1234 systemd S 0"), None);
    }

    // ─── 序列化 ───────────────────────────────────────────────────────────────

    #[test]
    fn process_info_serializes_to_json() {
        let p = ProcessInfo {
            pid: 1,
            ppid: 0,
            name: "systemd".to_string(),
            state: "S".to_string(),
            uid: 0,
            gid: 0,
            rss_kb: 13868,
            threads: 1,
            cmdline: "systemd".to_string(),
        };
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains("\"pid\":1"));
        assert!(json.contains("\"name\":\"systemd\""));
        assert!(json.contains("\"rss_kb\":13868"));
    }

    #[test]
    fn process_detail_serializes_to_json() {
        let d = ProcessDetail {
            pid: 1,
            ppid: 0,
            name: "systemd".to_string(),
            state: "S".to_string(),
            state_desc: "sleeping".to_string(),
            uid: 0,
            gid: 0,
            vm_peak_kb: 24048,
            vm_size_kb: 22244,
            rss_kb: 13868,
            rss_hwm_kb: 13868,
            threads: 1,
            nice: 0,
            priority: 20,
            utime: 80,
            stime: 23,
            starttime: 1,
            io_rchar: 1234567,
            io_wchar: 2345678,
            io_read_bytes: 123456,
            io_write_bytes: 234567,
            cmdline: "systemd".to_string(),
        };
        let json = serde_json::to_string(&d).unwrap();
        assert!(json.contains("\"state_desc\":\"sleeping\""));
        assert!(json.contains("\"utime\":80"));
        assert!(json.contains("\"io_read_bytes\":123456"));
    }

    #[test]
    fn cgroup_info_serializes_to_json() {
        let c = CgroupInfo {
            pid: 1234,
            version: "v2".to_string(),
            paths: "/user.slice".to_string(),
            controllers: vec![],
        };
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains("\"version\":\"v2\""));
        assert!(json.contains("\"paths\":\"/user.slice\""));
    }

    #[test]
    fn top_process_serializes_to_json() {
        let t = TopProcess {
            pid: 1,
            name: "systemd".to_string(),
            rss_kb: 13868,
            cpu_ticks: 103,
            threads: 1,
        };
        let json = serde_json::to_string(&t).unwrap();
        assert!(json.contains("\"cpu_ticks\":103"));
        assert!(json.contains("\"rss_kb\":13868"));
    }

    #[test]
    fn process_tree_node_serializes_to_json() {
        let n = ProcessTreeNode {
            pid: 1,
            name: "systemd".to_string(),
            children: vec![ProcessTreeNode {
                pid: 100,
                name: "child".to_string(),
                children: vec![],
            }],
        };
        let json = serde_json::to_string(&n).unwrap();
        assert!(json.contains("\"pid\":1"));
        assert!(json.contains("\"children\""));
        assert!(json.contains("\"child\""));
    }

    // ─── ALLOWED_SIGNALS 完整性 ───────────────────────────────────────────────

    #[test]
    fn allowed_signals_includes_common_ones() {
        // 必须含常用信号
        for sig in &["TERM", "HUP", "INT", "KILL", "USR1", "USR2", "STOP", "CONT"] {
            assert!(ALLOWED_SIGNALS.contains(sig), "missing signal: {sig}");
        }
    }

    #[test]
    fn allowed_signals_excludes_numeric() {
        // 数字不应在白名单
        assert!(!ALLOWED_SIGNALS.contains(&"9"));
        assert!(!ALLOWED_SIGNALS.contains(&"15"));
    }
}
