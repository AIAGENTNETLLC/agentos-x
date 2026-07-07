//! G-2 CUPS 打印服务：agent 工具族 `printer.*` 底层。
//!
//! 让 agent 能：
//! - **列出打印机**：`lpstat -p -v -d -a` 合并打印机/默认/接受状态；
//! - **添加/移除打印机**：`lpadmin -p <name> -v <uri> -m <model> -E` / `lpadmin -x <name>`；
//! - **设默认打印机**：`lpadmin -d <name>`；
//! - **打印文件**：`lp -d <printer> -n <copies> <file>`；
//! - **取消作业**：`cancel <job_id>` / `cancel -a <printer>`；
//! - **查询作业队列**：`lpstat -o`；
//! - **CUPS 状态**：`lpstat -t`（调度器/默认/打印机数/作业数）。
//!
//! 设计原则：
//! - 所有 CLI 不可用时返回结构化错误，不 panic；
//! - 解析函数与调用函数分离：解析函数纯函数、可单测；调用函数 spawn CLI；
//! - 安全校验：打印机名/设备 URI/文件路径严格校验，防 shell 注入与路径穿越；
//! - 单测通过样本解析实现，不真调 lpstat/lpadmin（CI 无 CUPS）。

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

// ─── 错误 ────────────────────────────────────────────────────────────────────

/// 打印机/CUPS 错误。
#[derive(Debug, thiserror::Error)]
pub enum PrinterError {
    #[error("cups not installed (lpstat/lpadmin/lp not in PATH)")]
    CupsNotInstalled,
    #[error("permission denied (need root/lpadmin for {0})")]
    PermissionDenied(String),
    #[error("invalid printer name `{0}`")]
    InvalidPrinterName(String),
    #[error("invalid device uri `{0}`")]
    InvalidDeviceUri(String),
    #[error("invalid file path `{0}`")]
    InvalidFilePath(String),
    #[error("printer `{0}` not found")]
    PrinterNotFound(String),
    #[error("job `{0}` not found")]
    JobNotFound(String),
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

fn has_lpstat() -> bool {
    Path::new("/usr/bin/lpstat").exists()
        || Path::new("/bin/lpstat").exists()
        || which_in_path("lpstat")
}

fn has_lpadmin() -> bool {
    Path::new("/usr/sbin/lpadmin").exists()
        || Path::new("/usr/bin/lpadmin").exists()
        || which_in_path("lpadmin")
}

fn has_lp() -> bool {
    Path::new("/usr/bin/lp").exists()
        || Path::new("/bin/lp").exists()
        || which_in_path("lp")
}

fn has_cancel() -> bool {
    Path::new("/usr/bin/cancel").exists()
        || Path::new("/bin/cancel").exists()
        || which_in_path("cancel")
}

/// 校验打印机名：仅字母数字/_/-，1-128 字符，禁 shell 元字符。
pub fn validate_printer_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 128 {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// 校验设备 URI：必须含 `://`，禁 shell 元字符，≤512 字符。
///
/// 合法示例：`socket://192.168.1.5:9100`、`ipp://printer.local:631/ipp/print`、
/// `usb://HP/LaserJet?serial=ABC123`、`lpd://server/queue`。
pub fn validate_device_uri(uri: &str) -> bool {
    if uri.is_empty() || uri.len() > 512 {
        return false;
    }
    if !uri.contains("://") {
        return false;
    }
    // 禁 shell 元字符（防注入）
    let forbidden = [';', '|', '&', '$', '`', '(', ')', '{', '}', '<', '>', '\n', '\r', '"', '\'', '\\', ' '];
    if uri.chars().any(|c| forbidden.contains(&c)) {
        return false;
    }
    true
}

/// 校验文件路径：必须存在且为文件，canonicalize 后校验。
pub fn validate_file_path(path: &str) -> Result<std::path::PathBuf, PrinterError> {
    if path.is_empty() || path.len() > 4096 {
        return Err(PrinterError::InvalidFilePath(path.to_string()));
    }
    // 禁 shell 元字符
    let forbidden = [';', '|', '&', '$', '`', '(', ')', '{', '}', '<', '>', '\n', '\r', '"', '\'', '\\'];
    if path.chars().any(|c| forbidden.contains(&c)) {
        return Err(PrinterError::InvalidFilePath(path.to_string()));
    }
    let p = std::path::PathBuf::from(path);
    let canonical = p.canonicalize().map_err(|e| {
        PrinterError::InvalidFilePath(format!("{}: {e}", path))
    })?;
    if !canonical.is_file() {
        return Err(PrinterError::InvalidFilePath(format!(
            "{} (not a regular file)",
            canonical.display()
        )));
    }
    Ok(canonical)
}

// ══════════════════════════════════════════════════════════════════════════════
// 数据结构
// ══════════════════════════════════════════════════════════════════════════════

/// 单台打印机信息。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PrinterInfo {
    /// 打印机名。
    pub name: String,
    /// 是否为默认打印机。
    pub is_default: bool,
    /// 是否启用（enabled/disabled）。
    pub enabled: bool,
    /// 是否接受作业（accepting/rejecting）。
    pub accepting: bool,
    /// 设备 URI（如 `socket://192.168.1.5:9100`）。
    pub device_uri: Option<String>,
    /// 状态描述（如 `idle`/`printing`/`paused`）。
    pub state: String,
}

/// 添加打印机结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AddResult {
    pub printer: String,
    pub success: bool,
    pub error: Option<String>,
}

/// 打印文件结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PrintResult {
    pub printer: String,
    /// 作业 ID（如 `HP-LaserJet-12`）。
    pub job_id: Option<String>,
    pub success: bool,
    pub error: Option<String>,
}

/// 取消作业结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CancelResult {
    pub printer: Option<String>,
    pub job_id: Option<String>,
    pub success: bool,
    pub error: Option<String>,
}

/// 单个打印作业。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PrintJob {
    /// 作业 ID（如 `HP-LaserJet-12`）。
    pub job_id: String,
    /// 所属打印机。
    pub printer: String,
    /// 提交用户。
    pub user: String,
    /// 文件大小（字节）。
    pub size: Option<u64>,
    /// 状态（如 `pending`/`holding`/`processing`）。
    pub state: String,
}

/// CUPS 整体状态（`lpstat -t` 解析结果）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CupsStatus {
    /// 调度器是否运行。
    pub scheduler_running: bool,
    /// 默认打印机。
    pub default_printer: Option<String>,
    /// 打印机总数。
    pub printer_count: usize,
    /// 作业总数。
    pub job_count: usize,
    /// 原始输出（用于审计）。
    pub raw_output: String,
}

// ══════════════════════════════════════════════════════════════════════════════
// 解析函数（纯函数·可单测）
// ══════════════════════════════════════════════════════════════════════════════

/// 解析 `lpstat -p` 输出 → Vec<PrinterInfo>（不含 device_uri/default）。
///
/// 格式示例：
/// ```text
/// printer HP-LaserJet is idle.  enabled since Mon Jan  1 10:00:00 2026
/// printer OfficeJet disabled since Mon Jan  1 11:00:00 2026 -
///   Reason: Pause
/// printer BadBoy is paused.  disabled since Mon Jan  1 12:00:00 2026
/// ```
pub fn parse_lpstat_p(text: &str) -> Vec<PrinterInfo> {
    let mut printers = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        // 仅处理 `printer <name> ...` 行
        if let Some(rest) = line.strip_prefix("printer ") {
            // 取打印机名（首个空白前）
            let name = match rest.split_whitespace().next() {
                Some(n) => n,
                None => continue,
            };
            // 判 enabled/disabled
            let enabled = !rest.contains("disabled");
            // 判状态描述
            let state = if rest.contains("is idle") {
                "idle".to_string()
            } else if rest.contains("is printing") {
                "printing".to_string()
            } else if rest.contains("is paused") || rest.contains("paused") {
                "paused".to_string()
            } else if rest.contains("disabled") {
                "disabled".to_string()
            } else {
                "unknown".to_string()
            };
            printers.push(PrinterInfo {
                name: name.to_string(),
                is_default: false, // 由 parse_lpstat_d 后处理
                enabled,
                accepting: true, // 默认 true，由 parse_lpstat_a 修正
                device_uri: None, // 由 parse_lpstat_v 填充
                state,
            });
        }
    }
    printers
}

/// 解析 `lpstat -v` 输出 → HashMap<name, uri>。
///
/// 格式示例：
/// ```text
/// device for HP-LaserJet: socket://192.168.1.5:9100
/// device for OfficeJet: usb://HP/OfficeJet?serial=ABC123
/// ```
pub fn parse_lpstat_v(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        // `device for <name>: <uri>`
        if let Some(rest) = line.strip_prefix("device for ") {
            if let Some((name, uri)) = rest.split_once(':') {
                let name = name.trim();
                let uri = uri.trim();
                if !name.is_empty() && !uri.is_empty() {
                    map.insert(name.to_string(), uri.to_string());
                }
            }
        }
    }
    map
}

/// 解析 `lpstat -d` 输出 → Option<default_name>。
///
/// 格式示例：
/// ```text
/// system default destination: HP-LaserJet
/// no system default destination
/// ```
pub fn parse_lpstat_d(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("system default destination:") {
            let name = rest.trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    None
}

/// 解析 `lpstat -a` 输出 → HashMap<name, accepting>。
///
/// 格式示例：
/// ```text
/// HP-LaserJet accepting requests since Mon Jan  1 10:00:00 2026
/// OfficeJet not accepting requests since Mon Jan  1 11:00:00 2026 -
///   Reason: Pause
/// ```
pub fn parse_lpstat_a(text: &str) -> HashMap<String, bool> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        // `<name> accepting requests ...` / `<name> not accepting requests ...`
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() >= 2 {
            let name = tokens[0];
            // tokens[1] = "accepting" 或 "not"
            if tokens[1] == "accepting" {
                map.insert(name.to_string(), true);
            } else if tokens[1] == "not" && tokens.len() >= 3 && tokens[2] == "accepting" {
                map.insert(name.to_string(), false);
            }
        }
    }
    map
}

/// 解析 `lp` 输出 → Option<job_id>。
///
/// 格式示例：
/// ```text
/// request id is HP-LaserJet-12 (1 file(s))
/// ```
pub fn parse_lp_job_id(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("request id is ") {
            // 取首个空白前 token 作为 job_id
            if let Some(job_id) = rest.split_whitespace().next() {
                return Some(job_id.to_string());
            }
        }
    }
    None
}

/// 解析 `lpstat -o` 输出 → Vec<PrintJob>。
///
/// 格式示例：
/// ```text
/// HP-LaserJet-12          kent            1024   Mon Jan  1 10:00:00 2026
/// OfficeJet-5             alice           512    Mon Jan  1 11:00:00 2026
/// ```
pub fn parse_lpstat_o(text: &str) -> Vec<PrintJob> {
    let mut jobs = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // 跳过说明性行：`no jobs`/`no printers` 等
        if line.starts_with("no jobs") || line.starts_with("no printers") {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 2 {
            continue;
        }
        let job_id = tokens[0];
        // job_id 必须形如 `<printer>-<n>`，且 n 为纯数字
        let (printer, n) = match job_id.rsplit_once('-') {
            Some((p, n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => (p, n),
            _ => continue, // 不符合 job_id 形态，跳过
        };
        let _ = n;
        let user = tokens[1].to_string();
        // size 为可选 token（数字）
        let size = tokens.get(2).and_then(|s| s.parse::<u64>().ok());
        // state 默认 pending（lpstat -o 不显式给出 state）
        jobs.push(PrintJob {
            job_id: job_id.to_string(),
            printer: printer.to_string(),
            user,
            size,
            state: "pending".to_string(),
        });
    }
    jobs
}

// ══════════════════════════════════════════════════════════════════════════════
// CLI 调用函数
// ══════════════════════════════════════════════════════════════════════════════

/// 列出所有打印机（合并 `lpstat -p -v -d -a`）。
pub fn printer_list() -> Result<Vec<PrinterInfo>, PrinterError> {
    if !has_lpstat() {
        return Err(PrinterError::CupsNotInstalled);
    }
    let output = Command::new("lpstat")
        .args(["-p", "-v", "-d", "-a"])
        .output()
        .map_err(|e| PrinterError::CommandFailed(format!("lpstat spawn: {e}")))?;
    if !output.status.success() {
        return Err(PrinterError::CommandFailed(format!(
            "lpstat -p -v -d -a exit {:?}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut printers = parse_lpstat_p(&text);
    let uris = parse_lpstat_v(&text);
    let default = parse_lpstat_d(&text);
    let accepting = parse_lpstat_a(&text);
    for p in &mut printers {
        if let Some(uri) = uris.get(&p.name) {
            p.device_uri = Some(uri.clone());
        }
        if let Some(d) = &default {
            if &p.name == d {
                p.is_default = true;
            }
        }
        if let Some(&acc) = accepting.get(&p.name) {
            p.accepting = acc;
        }
    }
    Ok(printers)
}

/// 添加打印机（`lpadmin -p <name> -v <uri> -m <model> -E`）。
///
/// 需 root 或 lpadmin 组。`-E` 启用打印机并接受作业。
/// model 示例：`everywhere`（ IPP Everywhere ）、`drv:///sample.drv/generic.ppd`。
pub fn printer_add(
    name: &str,
    uri: &str,
    model: &str,
) -> Result<AddResult, PrinterError> {
    if !validate_printer_name(name) {
        return Err(PrinterError::InvalidPrinterName(name.to_string()));
    }
    if !validate_device_uri(uri) {
        return Err(PrinterError::InvalidDeviceUri(uri.to_string()));
    }
    // model 校验：禁 shell 元字符
    let model_forbidden = [';', '|', '&', '$', '`', '(', ')', '{', '}', '<', '>', '\n', '\r', '"', '\'', ' '];
    if model.is_empty() || model.len() > 256
        || model.chars().any(|c| model_forbidden.contains(&c))
    {
        return Err(PrinterError::Parse(format!("invalid model: {model}")));
    }
    if !has_lpadmin() {
        return Err(PrinterError::CupsNotInstalled);
    }
    let output = Command::new("lpadmin")
        .args(["-p", name, "-v", uri, "-m", model, "-E"])
        .output()
        .map_err(|e| PrinterError::CommandFailed(format!("lpadmin spawn: {e}")))?;
    if output.status.success() {
        Ok(AddResult {
            printer: name.to_string(),
            success: true,
            error: None,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(PrinterError::PermissionDenied("lpadmin".to_string()));
        }
        Ok(AddResult {
            printer: name.to_string(),
            success: false,
            error: Some(stderr_str.to_string()),
        })
    }
}

/// 移除打印机（`lpadmin -x <name>`）。
pub fn printer_remove(name: &str) -> Result<AddResult, PrinterError> {
    if !validate_printer_name(name) {
        return Err(PrinterError::InvalidPrinterName(name.to_string()));
    }
    if !has_lpadmin() {
        return Err(PrinterError::CupsNotInstalled);
    }
    let output = Command::new("lpadmin")
        .args(["-x", name])
        .output()
        .map_err(|e| PrinterError::CommandFailed(format!("lpadmin spawn: {e}")))?;
    if output.status.success() {
        Ok(AddResult {
            printer: name.to_string(),
            success: true,
            error: None,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(PrinterError::PermissionDenied("lpadmin".to_string()));
        }
        if stderr_str.contains("No such") || stderr_str.contains("not found") {
            return Err(PrinterError::PrinterNotFound(name.to_string()));
        }
        Ok(AddResult {
            printer: name.to_string(),
            success: false,
            error: Some(stderr_str.to_string()),
        })
    }
}

/// 设默认打印机（`lpadmin -d <name>`）。
pub fn printer_set_default(name: &str) -> Result<AddResult, PrinterError> {
    if !validate_printer_name(name) {
        return Err(PrinterError::InvalidPrinterName(name.to_string()));
    }
    if !has_lpadmin() {
        return Err(PrinterError::CupsNotInstalled);
    }
    let output = Command::new("lpadmin")
        .args(["-d", name])
        .output()
        .map_err(|e| PrinterError::CommandFailed(format!("lpadmin spawn: {e}")))?;
    if output.status.success() {
        Ok(AddResult {
            printer: name.to_string(),
            success: true,
            error: None,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(PrinterError::PermissionDenied("lpadmin".to_string()));
        }
        if stderr_str.contains("No such") || stderr_str.contains("not found") {
            return Err(PrinterError::PrinterNotFound(name.to_string()));
        }
        Ok(AddResult {
            printer: name.to_string(),
            success: false,
            error: Some(stderr_str.to_string()),
        })
    }
}

/// 打印文件（`lp -d <printer> -n <copies> <file>`）。
///
/// copies 为 0 或负数时按 1 处理。打印失败时仍返回 PrintResult（不返回 Err），
/// 由调用方检查 success 字段。
pub fn print_file(
    printer: &str,
    file_path: &str,
    copies: i32,
) -> Result<PrintResult, PrinterError> {
    if !validate_printer_name(printer) {
        return Err(PrinterError::InvalidPrinterName(printer.to_string()));
    }
    let canonical = validate_file_path(file_path)?;
    if !has_lp() {
        return Err(PrinterError::CupsNotInstalled);
    }
    let n = if copies <= 0 { 1 } else { copies };
    let n_str = n.to_string();
    let path_str = canonical.to_string_lossy().to_string();
    let output = Command::new("lp")
        .args(["-d", printer, "-n", &n_str, &path_str])
        .output()
        .map_err(|e| PrinterError::CommandFailed(format!("lp spawn: {e}")))?;
    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let job_id = parse_lp_job_id(&stdout);
        Ok(PrintResult {
            printer: printer.to_string(),
            job_id,
            success: true,
            error: None,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(PrinterError::PermissionDenied("lp".to_string()));
        }
        if stderr_str.contains("unknown destination") || stderr_str.contains("No such") {
            return Err(PrinterError::PrinterNotFound(printer.to_string()));
        }
        Ok(PrintResult {
            printer: printer.to_string(),
            job_id: None,
            success: false,
            error: Some(stderr_str.to_string()),
        })
    }
}

/// 取消指定作业（`cancel <job_id>`）。
pub fn cancel_job(job_id: &str) -> Result<CancelResult, PrinterError> {
    // job_id 形如 `<printer>-<n>`，校验字符
    let id_forbidden = [';', '|', '&', '$', '`', '(', ')', '{', '}', '<', '>', '\n', '\r', '"', '\'', ' ', '\\'];
    if job_id.is_empty() || job_id.len() > 128
        || job_id.chars().any(|c| id_forbidden.contains(&c))
    {
        return Err(PrinterError::Parse(format!("invalid job id: {job_id}")));
    }
    if !has_cancel() {
        return Err(PrinterError::CupsNotInstalled);
    }
    let output = Command::new("cancel")
        .arg(job_id)
        .output()
        .map_err(|e| PrinterError::CommandFailed(format!("cancel spawn: {e}")))?;
    if output.status.success() {
        // job_id 形如 `<printer>-<n>`，拆出 printer
        let printer = job_id.rsplit_once('-').map(|(p, _)| p.to_string());
        Ok(CancelResult {
            printer,
            job_id: Some(job_id.to_string()),
            success: true,
            error: None,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(PrinterError::PermissionDenied("cancel".to_string()));
        }
        if stderr_str.contains("No such") || stderr_str.contains("not found") {
            return Err(PrinterError::JobNotFound(job_id.to_string()));
        }
        let printer = job_id.rsplit_once('-').map(|(p, _)| p.to_string());
        Ok(CancelResult {
            printer,
            job_id: Some(job_id.to_string()),
            success: false,
            error: Some(stderr_str.to_string()),
        })
    }
}

/// 取消指定打印机的所有作业（`cancel -a <printer>`）。
pub fn cancel_all(printer: &str) -> Result<CancelResult, PrinterError> {
    if !validate_printer_name(printer) {
        return Err(PrinterError::InvalidPrinterName(printer.to_string()));
    }
    if !has_cancel() {
        return Err(PrinterError::CupsNotInstalled);
    }
    let output = Command::new("cancel")
        .args(["-a", printer])
        .output()
        .map_err(|e| PrinterError::CommandFailed(format!("cancel spawn: {e}")))?;
    if output.status.success() {
        Ok(CancelResult {
            printer: Some(printer.to_string()),
            job_id: None,
            success: true,
            error: None,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(PrinterError::PermissionDenied("cancel".to_string()));
        }
        Ok(CancelResult {
            printer: Some(printer.to_string()),
            job_id: None,
            success: false,
            error: Some(stderr_str.to_string()),
        })
    }
}

/// 查询作业队列（`lpstat -o`）。
pub fn job_list() -> Result<Vec<PrintJob>, PrinterError> {
    if !has_lpstat() {
        return Err(PrinterError::CupsNotInstalled);
    }
    let output = Command::new("lpstat")
        .arg("-o")
        .output()
        .map_err(|e| PrinterError::CommandFailed(format!("lpstat spawn: {e}")))?;
    if !output.status.success() {
        // lpstat -o 在无作业时也可能返回非 0（视 CUPS 版本），返回空列表
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.trim().is_empty() {
            return Ok(Vec::new());
        }
        return Err(PrinterError::CommandFailed(format!(
            "lpstat -o exit {:?}: {}",
            output.status,
            stderr.trim()
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(parse_lpstat_o(&text))
}

/// 查询 CUPS 整体状态（`lpstat -t`）。
pub fn cups_status() -> Result<CupsStatus, PrinterError> {
    if !has_lpstat() {
        return Err(PrinterError::CupsNotInstalled);
    }
    let output = Command::new("lpstat")
        .arg("-t")
        .output()
        .map_err(|e| PrinterError::CommandFailed(format!("lpstat spawn: {e}")))?;
    let raw = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr);
    // 即使非 0，也尝试解析已有输出
    let mut scheduler_running = false;
    let mut default_printer = None;
    let mut printer_count = 0usize;
    let mut job_count = 0usize;

    for line in raw.lines() {
        let line = line.trim();
        if line.starts_with("scheduler is running") {
            scheduler_running = true;
        } else if line.starts_with("scheduler is not running") {
            scheduler_running = false;
        } else if let Some(rest) = line.strip_prefix("system default destination:") {
            let name = rest.trim();
            if !name.is_empty() {
                default_printer = Some(name.to_string());
            }
        } else if line.starts_with("printer ") {
            printer_count += 1;
        } else if line.starts_with("no printers") || line.starts_with("no jobs") {
            // 计数为 0
        }
    }
    // 作业计数：从 parse_lpstat_o 风格再扫一遍（行首形如 `<printer>-<数字>`）
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let first = line.split_whitespace().next().unwrap_or("");
        // 形如 `HP-LaserJet-12`
        if let Some((_, n)) = first.rsplit_once('-') {
            if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
                job_count += 1;
            }
        }
    }

    if !output.status.success() && stderr.trim().is_empty() == false && raw.trim().is_empty() {
        return Err(PrinterError::CommandFailed(format!(
            "lpstat -t exit {:?}: {}",
            output.status,
            stderr.trim()
        )));
    }

    Ok(CupsStatus {
        scheduler_running,
        default_printer,
        printer_count,
        job_count,
        raw_output: raw,
    })
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    // ─── validate_printer_name ────────────────────────────────────────────────

    #[test]
    fn validate_printer_name_valid() {
        assert!(validate_printer_name("HP-LaserJet"));
        assert!(validate_printer_name("OfficeJet_01"));
        assert!(validate_printer_name("printer-1"));
        assert!(validate_printer_name("P"));
        // 128 字符边界
        assert!(validate_printer_name(&"a".repeat(128)));
    }

    #[test]
    fn validate_printer_name_rejects_empty() {
        assert!(!validate_printer_name(""));
    }

    #[test]
    fn validate_printer_name_rejects_too_long() {
        assert!(!validate_printer_name(&"a".repeat(129)));
    }

    #[test]
    fn validate_printer_name_rejects_shell_metachars() {
        assert!(!validate_printer_name("foo;rm -rf /"));
        assert!(!validate_printer_name("foo$(cmd)"));
        assert!(!validate_printer_name("foo|bar"));
        assert!(!validate_printer_name("foo bar"));
        assert!(!validate_printer_name("foo>bar"));
        assert!(!validate_printer_name("foo`cmd`"));
        assert!(!validate_printer_name("foo'bar"));
    }

    // ─── validate_device_uri ──────────────────────────────────────────────────

    #[test]
    fn validate_device_uri_valid() {
        assert!(validate_device_uri("socket://192.168.1.5:9100"));
        assert!(validate_device_uri("ipp://printer.local:631/ipp/print"));
        assert!(validate_device_uri("usb://HP/LaserJet?serial=ABC123"));
        assert!(validate_device_uri("lpd://server/queue"));
        assert!(validate_device_uri("http://cups.local:631/printers/HP"));
    }

    #[test]
    fn validate_device_uri_rejects_no_scheme() {
        assert!(!validate_device_uri("192.168.1.5"));
        assert!(!validate_device_uri("HP-LaserJet"));
    }

    #[test]
    fn validate_device_uri_rejects_empty_and_too_long() {
        assert!(!validate_device_uri(""));
        assert!(!validate_device_uri(&format!("socket://{}.x", "a".repeat(600))));
    }

    #[test]
    fn validate_device_uri_rejects_shell_metachars() {
        assert!(!validate_device_uri("socket://host;rm -rf /"));
        assert!(!validate_device_uri("socket://host|bar"));
        assert!(!validate_device_uri("socket://host$(cmd)"));
        assert!(!validate_device_uri("socket://host`cmd`"));
        assert!(!validate_device_uri("socket://host'x"));
        assert!(!validate_device_uri("socket://host\"x"));
        assert!(!validate_device_uri("socket://host bar"));
    }

    // ─── parse_lpstat_p ───────────────────────────────────────────────────────

    #[test]
    fn parse_lpstat_p_single_idle() {
        let text = "printer HP-LaserJet is idle.  enabled since Mon Jan  1 10:00:00 2026\n";
        let v = parse_lpstat_p(text);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].name, "HP-LaserJet");
        assert!(v[0].enabled);
        assert_eq!(v[0].state, "idle");
        assert!(!v[0].is_default);
    }

    #[test]
    fn parse_lpstat_p_disabled() {
        let text = "printer OfficeJet disabled since Mon Jan  1 11:00:00 2026 -\n";
        let v = parse_lpstat_p(text);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].name, "OfficeJet");
        assert!(!v[0].enabled);
        assert_eq!(v[0].state, "disabled");
    }

    #[test]
    fn parse_lpstat_p_paused() {
        let text = "printer BadBoy is paused.  disabled since Mon Jan  1 12:00:00 2026\n";
        let v = parse_lpstat_p(text);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].name, "BadBoy");
        assert_eq!(v[0].state, "paused");
    }

    #[test]
    fn parse_lpstat_p_multiple() {
        let text = "\
printer HP-LaserJet is idle.  enabled since Mon Jan  1 10:00:00 2026
printer OfficeJet disabled since Mon Jan  1 11:00:00 2026 -
printer BadBoy is printing.  enabled since Mon Jan  1 12:00:00 2026
";
        let v = parse_lpstat_p(text);
        assert_eq!(v.len(), 3);
        assert_eq!(v[0].name, "HP-LaserJet");
        assert!(v[0].enabled);
        assert_eq!(v[1].name, "OfficeJet");
        assert!(!v[1].enabled);
        assert_eq!(v[2].name, "BadBoy");
        assert_eq!(v[2].state, "printing");
    }

    #[test]
    fn parse_lpstat_p_empty() {
        assert!(parse_lpstat_p("").is_empty());
        assert!(parse_lpstat_p("no printers\n").is_empty());
    }

    #[test]
    fn parse_lpstat_p_skips_reason_lines() {
        // 续行（Reason）应被跳过
        let text = "\
printer OfficeJet disabled since Mon Jan  1 11:00:00 2026 -
\tReason: Pause
";
        let v = parse_lpstat_p(text);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].name, "OfficeJet");
    }

    // ─── parse_lpstat_v ───────────────────────────────────────────────────────

    #[test]
    fn parse_lpstat_v_single() {
        let text = "device for HP-LaserJet: socket://192.168.1.5:9100\n";
        let m = parse_lpstat_v(text);
        assert_eq!(m.get("HP-LaserJet"), Some(&"socket://192.168.1.5:9100".to_string()));
    }

    #[test]
    fn parse_lpstat_v_multiple() {
        let text = "\
device for HP-LaserJet: socket://192.168.1.5:9100
device for OfficeJet: usb://HP/OfficeJet?serial=ABC123
";
        let m = parse_lpstat_v(text);
        assert_eq!(m.len(), 2);
        assert_eq!(m.get("HP-LaserJet"), Some(&"socket://192.168.1.5:9100".to_string()));
        assert_eq!(m.get("OfficeJet"), Some(&"usb://HP/OfficeJet?serial=ABC123".to_string()));
    }

    #[test]
    fn parse_lpstat_v_empty() {
        assert!(parse_lpstat_v("").is_empty());
        assert!(parse_lpstat_v("no devices\n").is_empty());
    }

    // ─── parse_lpstat_d ───────────────────────────────────────────────────────

    #[test]
    fn parse_lpstat_d_present() {
        let text = "system default destination: HP-LaserJet\n";
        assert_eq!(parse_lpstat_d(text), Some("HP-LaserJet".to_string()));
    }

    #[test]
    fn parse_lpstat_d_none() {
        let text = "no system default destination\n";
        assert_eq!(parse_lpstat_d(text), None);
    }

    #[test]
    fn parse_lpstat_d_empty() {
        assert_eq!(parse_lpstat_d(""), None);
    }

    // ─── parse_lpstat_a ───────────────────────────────────────────────────────

    #[test]
    fn parse_lpstat_a_accepting() {
        let text = "HP-LaserJet accepting requests since Mon Jan  1 10:00:00 2026\n";
        let m = parse_lpstat_a(text);
        assert_eq!(m.get("HP-LaserJet"), Some(&true));
    }

    #[test]
    fn parse_lpstat_a_rejecting() {
        let text = "OfficeJet not accepting requests since Mon Jan  1 11:00:00 2026 -\n";
        let m = parse_lpstat_a(text);
        assert_eq!(m.get("OfficeJet"), Some(&false));
    }

    #[test]
    fn parse_lpstat_a_mixed() {
        let text = "\
HP-LaserJet accepting requests since Mon Jan  1 10:00:00 2026
OfficeJet not accepting requests since Mon Jan  1 11:00:00 2026 -
";
        let m = parse_lpstat_a(text);
        assert_eq!(m.len(), 2);
        assert_eq!(m.get("HP-LaserJet"), Some(&true));
        assert_eq!(m.get("OfficeJet"), Some(&false));
    }

    // ─── parse_lp_job_id ──────────────────────────────────────────────────────

    #[test]
    fn parse_lp_job_id_present() {
        let text = "request id is HP-LaserJet-12 (1 file(s))\n";
        assert_eq!(parse_lp_job_id(text), Some("HP-LaserJet-12".to_string()));
    }

    #[test]
    fn parse_lp_job_id_none() {
        assert_eq!(parse_lp_job_id(""), None);
        assert_eq!(parse_lp_job_id("some other text\n"), None);
    }

    // ─── parse_lpstat_o ───────────────────────────────────────────────────────

    #[test]
    fn parse_lpstat_o_single() {
        let text = "HP-LaserJet-12          kent            1024   Mon Jan  1 10:00:00 2026\n";
        let v = parse_lpstat_o(text);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].job_id, "HP-LaserJet-12");
        assert_eq!(v[0].printer, "HP-LaserJet");
        assert_eq!(v[0].user, "kent");
        assert_eq!(v[0].size, Some(1024));
        assert_eq!(v[0].state, "pending");
    }

    #[test]
    fn parse_lpstat_o_multiple() {
        let text = "\
HP-LaserJet-12          kent            1024   Mon Jan  1 10:00:00 2026
OfficeJet-5             alice           512    Mon Jan  1 11:00:00 2026
";
        let v = parse_lpstat_o(text);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].job_id, "HP-LaserJet-12");
        assert_eq!(v[0].printer, "HP-LaserJet");
        assert_eq!(v[1].job_id, "OfficeJet-5");
        assert_eq!(v[1].printer, "OfficeJet");
    }

    #[test]
    fn parse_lpstat_o_empty() {
        assert!(parse_lpstat_o("").is_empty());
        assert!(parse_lpstat_o("no jobs\n").is_empty());
    }

    #[test]
    fn parse_lpstat_o_no_size() {
        // 某些 CUPS 版本不显示文件大小
        let text = "HP-LaserJet-12          kent            Mon Jan  1 10:00:00 2026\n";
        let v = parse_lpstat_o(text);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].size, None);
    }

    // ─── CupsStatus 序列化 ────────────────────────────────────────────────────

    #[test]
    fn printer_info_serializes_to_json() {
        let p = PrinterInfo {
            name: "HP-LaserJet".to_string(),
            is_default: true,
            enabled: true,
            accepting: true,
            device_uri: Some("socket://192.168.1.5:9100".to_string()),
            state: "idle".to_string(),
        };
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains("\"name\":\"HP-LaserJet\""));
        assert!(json.contains("\"is_default\":true"));
        assert!(json.contains("\"state\":\"idle\""));
    }

    #[test]
    fn cups_status_serializes_to_json() {
        let s = CupsStatus {
            scheduler_running: true,
            default_printer: Some("HP-LaserJet".to_string()),
            printer_count: 3,
            job_count: 2,
            raw_output: "scheduler is running\n".to_string(),
        };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"scheduler_running\":true"));
        assert!(json.contains("\"printer_count\":3"));
    }

    #[test]
    fn add_result_serializes() {
        let r = AddResult {
            printer: "P1".to_string(),
            success: true,
            error: None,
        };
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"success\":true"));
    }

    #[test]
    fn print_result_serializes() {
        let r = PrintResult {
            printer: "P1".to_string(),
            job_id: Some("P1-1".to_string()),
            success: true,
            error: None,
        };
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"job_id\":\"P1-1\""));
    }

    #[test]
    fn cancel_result_serializes() {
        let r = CancelResult {
            printer: Some("P1".to_string()),
            job_id: Some("P1-1".to_string()),
            success: true,
            error: None,
        };
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"printer\":\"P1\""));
    }

    #[test]
    fn print_job_serializes() {
        let j = PrintJob {
            job_id: "P1-1".to_string(),
            printer: "P1".to_string(),
            user: "kent".to_string(),
            size: Some(1024),
            state: "pending".to_string(),
        };
        let json = serde_json::to_string(&j).unwrap();
        assert!(json.contains("\"user\":\"kent\""));
    }
}
