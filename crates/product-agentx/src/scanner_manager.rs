//! G-3 SANE 扫描服务：agent 工具族 `scanner.*` 底层。
//!
//! 让 agent 能：
//! - **列出扫描设备**：`scanimage -L` 解析设备列表；
//! - **查询设备详情**：`scanimage -d <device> -A` 解析设备参数/选项；
//! - **扫描文件**：`scanimage -d <device> --format=<fmt> --resolution=<dpi>
//!   --mode=<mode> -x <w> -y <h> > <output>`；
//! - **批量扫描**：循环 scanimage 多次，输出文件名按序号生成；
//! - **设备状态**：解析 SANE 后端诊断（`SANE_DEBUG_*` 环境变量开启时）。
//!
//! 设计原则：
//! - 所有 CLI 不可用时返回结构化错误，不 panic；
//! - 解析函数与调用函数分离：解析函数纯函数、可单测；调用函数 spawn CLI；
//! - 安全校验：设备名/输出路径严格校验，防 shell 注入与路径穿越；
//! - 输出文件写入由调用方控制路径，scanimage 输出到 stdout → 文件；
//! - 单测通过样本解析实现，不真调 scanimage（CI 无 SANE/无扫描仪）。

use std::path::Path;
use std::process::{Command, Stdio};
use std::io::Write as _;

// ─── 错误 ────────────────────────────────────────────────────────────────────

/// 扫描/SANE 错误。
#[derive(Debug, thiserror::Error)]
pub enum ScannerError {
    #[error("sane not installed (scanimage not in PATH)")]
    SaneNotInstalled,
    #[error("permission denied (need scanner/saned group for {0})")]
    PermissionDenied(String),
    #[error("invalid device name `{0}`")]
    InvalidDeviceName(String),
    #[error("invalid output path `{0}`")]
    InvalidOutputPath(String),
    #[error("invalid format `{0}` (allowed: pnm, tiff, png, jpeg)")]
    InvalidFormat(String),
    #[error("invalid mode `{0}` (allowed: lineart, gray, color)")]
    InvalidMode(String),
    #[error("invalid resolution `{0}` (1-9600 dpi)")]
    InvalidResolution(u32),
    #[error("invalid dimension `{0}` (1-65535)")]
    InvalidDimension(u32),
    #[error("device `{0}` not found")]
    DeviceNotFound(String),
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

fn has_scanimage() -> bool {
    Path::new("/usr/bin/scanimage").exists()
        || Path::new("/bin/scanimage").exists()
        || which_in_path("scanimage")
}

/// 校验设备名：仅字母数字/_/-/:/./?，1-256 字符，禁 shell 元字符。
///
/// SANE 设备名示例：`epson:libusb:001:002`、`net:192.168.1.5:epson:libusb:001:002`、
/// `hpaio:/usb/OfficeJet?serial=ABC123`。
pub fn validate_device_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 256 {
        return false;
    }
    // 禁 shell 元字符
    let forbidden = [';', '|', '&', '$', '`', '(', ')', '{', '}', '<', '>', '\n', '\r', '"', '\'', '\\', ' '];
    if name.chars().any(|c| forbidden.contains(&c)) {
        return false;
    }
    // 允许字母数字/_/-/:/./?/=（SANE hpaio 后端含 / ? =）
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == ':' || c == '.' || c == '/' || c == '?' || c == '=')
}

/// 校验输出路径：父目录必须存在且可写，文件名合法。
pub fn validate_output_path(path: &str) -> Result<std::path::PathBuf, ScannerError> {
    if path.is_empty() || path.len() > 4096 {
        return Err(ScannerError::InvalidOutputPath(path.to_string()));
    }
    let forbidden = [';', '|', '&', '$', '`', '(', ')', '{', '}', '<', '>', '\n', '\r', '"', '\'', '\\'];
    if path.chars().any(|c| forbidden.contains(&c)) {
        return Err(ScannerError::InvalidOutputPath(path.to_string()));
    }
    let p = std::path::PathBuf::from(path);
    let parent = p.parent().ok_or_else(|| {
        ScannerError::InvalidOutputPath(format!("{} (no parent dir)", path))
    })?;
    if parent.as_os_str().is_empty() {
        return Err(ScannerError::InvalidOutputPath(format!(
            "{} (no parent dir)",
            path
        )));
    }
    // 父目录必须存在且为目录
    let canonical_parent = parent.canonicalize().map_err(|e| {
        ScannerError::InvalidOutputPath(format!("parent {}: {e}", parent.display()))
    })?;
    if !canonical_parent.is_dir() {
        return Err(ScannerError::InvalidOutputPath(format!(
            "{} (parent not a directory)",
            canonical_parent.display()
        )));
    }
    let file_name = p
        .file_name()
        .ok_or_else(|| ScannerError::InvalidOutputPath(format!("{} (no file name)", path)))?
        .to_string_lossy()
        .to_string();
    if file_name.is_empty() || file_name == "." || file_name == ".." {
        return Err(ScannerError::InvalidOutputPath(format!("{} (invalid file name)", path)));
    }
    // 重组 canonical 路径
    let canonical = canonical_parent.join(&file_name);
    Ok(canonical)
}

/// 校验格式：仅允许 pnm/tiff/png/jpeg。
pub fn validate_format(fmt: &str) -> Result<(), ScannerError> {
    match fmt {
        "pnm" | "tiff" | "png" | "jpeg" => Ok(()),
        _ => Err(ScannerError::InvalidFormat(fmt.to_string())),
    }
}

/// 校验扫描模式：仅允许 lineart/gray/color。
pub fn validate_mode(mode: &str) -> Result<(), ScannerError> {
    match mode {
        "lineart" | "gray" | "color" => Ok(()),
        _ => Err(ScannerError::InvalidMode(mode.to_string())),
    }
}

/// 校验分辨率：1-9600 dpi。
pub fn validate_resolution(dpi: u32) -> Result<(), ScannerError> {
    if dpi == 0 || dpi > 9600 {
        Err(ScannerError::InvalidResolution(dpi))
    } else {
        Ok(())
    }
}

/// 校验尺寸：1-65535。
pub fn validate_dimension(dim: u32) -> Result<(), ScannerError> {
    if dim == 0 || dim > 65535 {
        Err(ScannerError::InvalidDimension(dim))
    } else {
        Ok(())
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 数据结构
// ══════════════════════════════════════════════════════════════════════════════

/// 扫描设备信息。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScannerDevice {
    /// 设备名（如 `epson:libusb:001:002`）。
    pub device: String,
    /// 设备类型（如 `flatbed scanner`）。
    pub kind: String,
    /// 厂商/型号描述。
    pub vendor: String,
    /// 型号。
    pub model: String,
}

/// 扫描设备选项（来自 `scanimage -d <device> -A`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScannerOption {
    /// 选项名（如 `--mode`/`--resolution`/`-x`/`-y`）。
    pub name: String,
    /// 描述（如 `Scan mode`/`Resolution of scan`/`Scan width`）。
    pub description: String,
    /// 当前值。
    pub current: String,
    /// 可选值（枚举型选项）。
    pub allowed_values: Vec<String>,
    /// 范围最小值（数值型选项）。
    pub min: Option<String>,
    /// 范围最大值（数值型选项）。
    pub max: Option<String>,
    /// 步长（数值型选项）。
    pub step: Option<String>,
}

/// 设备参数列表。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeviceParams {
    pub device: String,
    pub options: Vec<ScannerOption>,
    pub raw_output: String,
}

/// 扫描结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScanResult {
    pub device: String,
    /// 输出文件路径。
    pub output: String,
    /// 文件大小（字节）。
    pub size: u64,
    pub success: bool,
    pub error: Option<String>,
}

/// 批量扫描结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BatchScanResult {
    pub device: String,
    pub results: Vec<ScanResult>,
    pub success_count: usize,
    pub failure_count: usize,
}

// ══════════════════════════════════════════════════════════════════════════════
// 解析函数（纯函数·可单测）
// ══════════════════════════════════════════════════════════════════════════════

/// 解析 `scanimage -L` 输出 → Vec<ScannerDevice>。
///
/// 格式示例：
/// ```text
/// device `epson:libusb:001:002' is a Epson Perfection V39 flatbed scanner
/// device `hpaio:/usb/OfficeJet_5200?serial=ABC123' is a HP OfficeJet 5200 all-in-one
/// device `net:192.168.1.5:epson:libusb:001:002' is a Epson Perfection V39 flatbed scanner
/// ```
pub fn parse_scanimage_l(text: &str) -> Vec<ScannerDevice> {
    let mut devices = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        // `device `<name>' is a <description>`
        if let Some(rest) = line.strip_prefix("device `") {
            if let Some((name, after)) = rest.split_once("' ") {
                let name = name.trim();
                if name.is_empty() {
                    continue;
                }
                // after 形如 "is a Epson Perfection V39 flatbed scanner"
                let after = after.trim();
                let desc = if let Some(d) = after.strip_prefix("is a ") {
                    d.trim()
                } else {
                    after
                };
                let (vendor, model, kind) = parse_device_desc(desc);
                devices.push(ScannerDevice {
                    device: name.to_string(),
                    kind,
                    vendor,
                    model,
                });
            }
        }
    }
    devices
}

/// 解析设备描述字符串 → (vendor, model, kind)。
///
/// 示例：
/// - `Epson Perfection V39 flatbed scanner` → (`Epson`, `Perfection V39`, `flatbed scanner`)
/// - `HP OfficeJet 5200 all-in-one` → (`HP`, `OfficeJet 5200`, `all-in-one`)
/// - `Canon CanoScan LiDE 400 flatbed scanner` → (`Canon`, `CanoScan LiDE 400`, `flatbed scanner`)
fn parse_device_desc(desc: &str) -> (String, String, String) {
    let lower = desc.to_lowercase();
    let mut kind = String::new();
    for k in &[
        "flatbed scanner",
        "sheetfed scanner",
        "film scanner",
        "handheld scanner",
        "all-in-one",
        "scanner",
    ] {
        if lower.contains(k) {
            kind = k.to_string();
            break;
        }
    }
    if kind.is_empty() {
        kind = "unknown".to_string();
    }
    // 去掉 kind 部分，剩下 vendor + model
    let kind_idx = lower.find(&kind).unwrap_or(desc.len());
    let vendor_model = desc[..kind_idx].trim();
    // vendor 为首个单词
    let mut iter = vendor_model.split_whitespace();
    let vendor = iter.next().unwrap_or("").to_string();
    let model: String = iter.collect::<Vec<_>>().join(" ");
    (vendor, model, kind)
}

/// 解析 `scanimage -d <device> -A` 输出 → DeviceParams。
///
/// 格式示例：
/// ```text
/// Output format is not setted to any file format. Using pnm as default.
/// All options specific to device `epson:libusb:001:002'
///   Scan mode:
///     --mode lineart|gray|color [gray]
///         Selects the scan mode (e.g., lineart, gray, and color).
///   Geometry:
///     -l 0..215.9mm [0]
///         Top-left x position of scan area.
///     -t 0..297.18mm [0]
///         Top-left y position of scan area.
///     -x 0..215.9mm [215.9]
///         Width of scan-area.
///     -y 0..297.18mm [297.18]
///         Height of scan-area.
///     --resolution 50..2400dpi [50] (50)
///         Sets the resolution of the scan.
/// ```
pub fn parse_scanimage_a(device: &str, text: &str) -> DeviceParams {
    let mut options = Vec::new();
    let mut current_section = String::new();

    for line in text.lines() {
        let line = line.trim_end();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // 段落标题（如 `Scan mode:`/`Geometry:`）
        if !line.starts_with(' ')
            && trimmed.ends_with(':')
            && !trimmed.starts_with("--")
            && !trimmed.starts_with('-')
        {
            current_section = trimmed.trim_end_matches(':').to_string();
            continue;
        }
        // 选项行：`    --mode lineart|gray|color [gray]` 或 `    -x 0..215.9mm [215.9]`
        let prefix = if line.starts_with("    ") { Some("    ") } else { None };
        if prefix.is_some() && (trimmed.starts_with("--") || trimmed.starts_with('-')) {
            if let Some(opt) = parse_option_line(trimmed, &current_section) {
                options.push(opt);
            }
        }
    }
    DeviceParams {
        device: device.to_string(),
        options,
        raw_output: text.to_string(),
    }
}

/// 解析单行选项 → ScannerOption。
///
/// 格式：
/// - `--mode lineart|gray|color [gray]` → 枚举型，allowed=[lineart,gray,color], current=gray
/// - `--resolution 50..2400dpi [50] (50)` → 数值型，min=50, max=2400, step=50, current=50
/// - `-l 0..215.9mm [0]` → 数值型，min=0, max=215.9, current=0
/// - `--brightness -100..100% (in steps of 1) [0]` → 数值型
fn parse_option_line(line: &str, section: &str) -> Option<ScannerOption> {
    // 拆出选项名（首个空白前 token，必须以 - 开头）
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.is_empty() {
        return None;
    }
    let name = tokens[0];
    if !name.starts_with('-') {
        return None;
    }
    let name = name.to_string();
    let mut description = String::new();
    let mut current = String::new();
    let mut allowed_values = Vec::new();
    let mut min = None;
    let mut max = None;
    let mut step = None;

    // 找 [current] 字段（最后一个 [..] 形式的 token）
    let rest_after_name = &line[name.len()..].trim();
    // 拆分 [current] 部分
    if let Some(bracket_start) = rest_after_name.rfind('[') {
        if let Some(bracket_end) = rest_after_name[bracket_start..].find(']') {
            let current_str = &rest_after_name[bracket_start + 1..bracket_start + bracket_end];
            current = current_str.to_string();
        }
    }
    // 拆分 (step) 部分
    if let Some(paren_start) = rest_after_name.rfind('(') {
        if let Some(paren_end) = rest_after_name[paren_start..].find(')') {
            let step_str = &rest_after_name[paren_start + 1..paren_start + paren_end];
            // 步长形如 `50` 或 `in steps of 1`
            if let Some(s) = step_str.strip_prefix("in steps of ") {
                step = Some(s.to_string());
            } else if step_str.parse::<f64>().is_ok() {
                step = Some(step_str.to_string());
            }
        }
    }
    // 拆分选项值部分（去掉 [current] 和 (step) 后）
    let value_part: String = rest_after_name
        .chars()
        .take_while(|c| *c != '[' && *c != '(')
        .collect::<String>()
        .trim()
        .to_string();
    if !value_part.is_empty() {
        // 枚举型：`lineart|gray|color`
        if value_part.contains('|') {
            allowed_values = value_part.split('|').map(|s| s.trim().to_string()).collect();
        } else if value_part.contains("..") {
            // 数值型：`50..2400dpi` 或 `0..215.9mm` 或 `-100..100%`
            // 提取 min 和 max
            let dots_pos = value_part.find("..").unwrap();
            let min_str: String = value_part[..dots_pos]
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
                .collect();
            let after_dots = &value_part[dots_pos + 2..];
            // 跳过更多 `.`（如 `..` 之后可能有额外 `.`）
            let after_dots = after_dots.trim_start_matches('.');
            let max_str: String = after_dots
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if !min_str.is_empty() {
                min = Some(min_str);
            }
            if !max_str.is_empty() {
                max = Some(max_str);
            }
        }
    }

    let _ = section;
    // description 留空（实际场景由后续行提供，此处不展开多行解析）
    Some(ScannerOption {
        name,
        description,
        current,
        allowed_values,
        min,
        max,
        step,
    })
}

// ══════════════════════════════════════════════════════════════════════════════
// CLI 调用函数
// ══════════════════════════════════════════════════════════════════════════════

/// 列出扫描设备（`scanimage -L`）。
pub fn scanner_list() -> Result<Vec<ScannerDevice>, ScannerError> {
    if !has_scanimage() {
        return Err(ScannerError::SaneNotInstalled);
    }
    let output = Command::new("scanimage")
        .arg("-L")
        .output()
        .map_err(|e| ScannerError::CommandFailed(format!("scanimage spawn: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(ScannerError::PermissionDenied("scanner".to_string()));
        }
        return Err(ScannerError::CommandFailed(format!(
            "scanimage -L exit {:?}: {}",
            output.status,
            stderr_str
        )));
    }
    // scanimage -L 通常输出到 stderr（不是 stdout）
    let text = if !output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stdout).to_string()
    } else {
        String::from_utf8_lossy(&output.stderr).to_string()
    };
    Ok(parse_scanimage_l(&text))
}

/// 查询设备参数（`scanimage -d <device> -A`）。
pub fn scanner_params(device: &str) -> Result<DeviceParams, ScannerError> {
    if !validate_device_name(device) {
        return Err(ScannerError::InvalidDeviceName(device.to_string()));
    }
    if !has_scanimage() {
        return Err(ScannerError::SaneNotInstalled);
    }
    let output = Command::new("scanimage")
        .args(["-d", device, "-A"])
        .output()
        .map_err(|e| ScannerError::CommandFailed(format!("scanimage spawn: {e}")))?;
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(ScannerError::PermissionDenied(device.to_string()));
        }
        if stderr_str.contains("No devices") || stderr_str.contains("not found") || stderr_str.contains("Unknown device") {
            return Err(ScannerError::DeviceNotFound(device.to_string()));
        }
        return Err(ScannerError::CommandFailed(format!(
            "scanimage -A exit {:?}: {}",
            output.status,
            stderr_str
        )));
    }
    Ok(parse_scanimage_a(device, &text))
}

/// 扫描文件到指定路径。
///
/// 命令：`scanimage -d <device> --format=<fmt> --resolution=<dpi> --mode=<mode>
/// -x <w> -y <h> > <output>`
///
/// 输出到 stdout 然后捕获写入文件。
pub fn scan(
    device: &str,
    output_path: &str,
    format: &str,
    resolution: u32,
    mode: &str,
    width_mm: Option<u32>,
    height_mm: Option<u32>,
) -> Result<ScanResult, ScannerError> {
    if !validate_device_name(device) {
        return Err(ScannerError::InvalidDeviceName(device.to_string()));
    }
    let canonical_output = validate_output_path(output_path)?;
    validate_format(format)?;
    validate_resolution(resolution)?;
    validate_mode(mode)?;
    if let Some(w) = width_mm {
        validate_dimension(w)?;
    }
    if let Some(h) = height_mm {
        validate_dimension(h)?;
    }
    if !has_scanimage() {
        return Err(ScannerError::SaneNotInstalled);
    }

    let format_arg = format!("--format={format}");
    let res_arg = format!("--resolution={resolution}");
    let mode_arg = format!("--mode={mode}");

    let mut cmd = Command::new("scanimage");
    cmd.args(["-d", device, &format_arg, &res_arg, &mode_arg]);
    if let Some(w) = width_mm {
        let w_str = w.to_string();
        cmd.args(["-x", &w_str]);
    }
    if let Some(h) = height_mm {
        let h_str = h.to_string();
        cmd.args(["-y", &h_str]);
    }
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| ScannerError::CommandFailed(format!("scanimage spawn: {e}")))?;

    // 捕获 stdout 写入文件
    let mut file = std::fs::File::create(&canonical_output).map_err(|e| {
        ScannerError::Io(format!("create {}: {e}", canonical_output.display()))
    })?;
    let mut total_size: u64 = 0;
    if let Some(mut stdout) = child.stdout.take() {
        use std::io::Read;
        let mut buf = [0u8; 8192];
        loop {
            match stdout.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if let Err(e) = file.write_all(&buf[..n]) {
                        let _ = child.kill();
                        return Err(ScannerError::Io(format!(
                            "write {}: {e}",
                            canonical_output.display()
                        )));
                    }
                    total_size += n as u64;
                }
                Err(e) => {
                    let _ = child.kill();
                    return Err(ScannerError::Io(format!("read stdout: {e}")));
                }
            }
        }
        let _ = file.flush();
    }
    let output = child
        .wait_with_output()
        .map_err(|e| ScannerError::CommandFailed(format!("scanimage wait: {e}")))?;

    if output.status.success() {
        Ok(ScanResult {
            device: device.to_string(),
            output: canonical_output.to_string_lossy().to_string(),
            size: total_size,
            success: true,
            error: None,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(ScannerError::PermissionDenied(device.to_string()));
        }
        if stderr_str.contains("No devices") || stderr_str.contains("not found") || stderr_str.contains("Unknown device") {
            return Err(ScannerError::DeviceNotFound(device.to_string()));
        }
        Ok(ScanResult {
            device: device.to_string(),
            output: canonical_output.to_string_lossy().to_string(),
            size: total_size,
            success: false,
            error: Some(stderr_str.to_string()),
        })
    }
}

/// 批量扫描：扫描 N 次到 `output_pattern` 路径（含 `{n}` 占位符）。
///
/// 例如：`output_pattern = "/tmp/scan-{n}.pnm"`, count = 3 → 生成
/// `/tmp/scan-1.pnm`、`/tmp/scan-2.pnm`、`/tmp/scan-3.pnm`。
pub fn batch_scan(
    device: &str,
    output_pattern: &str,
    count: u32,
    format: &str,
    resolution: u32,
    mode: &str,
    width_mm: Option<u32>,
    height_mm: Option<u32>,
) -> Result<BatchScanResult, ScannerError> {
    if !validate_device_name(device) {
        return Err(ScannerError::InvalidDeviceName(device.to_string()));
    }
    if count == 0 {
        return Err(ScannerError::Parse("count must be > 0".to_string()));
    }
    if !output_pattern.contains("{n}") {
        return Err(ScannerError::Parse(
            "output_pattern must contain {n} placeholder".to_string(),
        ));
    }
    validate_format(format)?;
    validate_resolution(resolution)?;
    validate_mode(mode)?;
    if let Some(w) = width_mm {
        validate_dimension(w)?;
    }
    if let Some(h) = height_mm {
        validate_dimension(h)?;
    }

    let mut results = Vec::with_capacity(count as usize);
    let mut success_count = 0usize;
    let mut failure_count = 0usize;

    for i in 1..=count {
        let output_path = output_pattern.replace("{n}", &i.to_string());
        match scan(
            device,
            &output_path,
            format,
            resolution,
            mode,
            width_mm,
            height_mm,
        ) {
            Ok(r) => {
                if r.success {
                    success_count += 1;
                } else {
                    failure_count += 1;
                }
                results.push(r);
            }
            Err(e) => {
                failure_count += 1;
                results.push(ScanResult {
                    device: device.to_string(),
                    output: output_path,
                    size: 0,
                    success: false,
                    error: Some(e.to_string()),
                });
            }
        }
    }

    Ok(BatchScanResult {
        device: device.to_string(),
        results,
        success_count,
        failure_count,
    })
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    // ─── validate_device_name ──────────────────────────────────────────────────

    #[test]
    fn validate_device_name_valid() {
        assert!(validate_device_name("epson:libusb:001:002"));
        // SANE hpaio 后端设备名含 / 和 ?
        assert!(validate_device_name("hpaio:/usb/OfficeJet?serial=ABC123"));
        assert!(validate_device_name("net:192.168.1.5:epson:libusb:001:002"));
        assert!(validate_device_name("v39:001"));
        // 256 字符边界
        assert!(validate_device_name(&"a".repeat(256)));
    }

    #[test]
    fn validate_device_name_rejects_empty() {
        assert!(!validate_device_name(""));
    }

    #[test]
    fn validate_device_name_rejects_too_long() {
        assert!(!validate_device_name(&"a".repeat(257)));
        assert!(validate_device_name(&"a".repeat(256)));
    }

    #[test]
    fn validate_device_name_rejects_shell_metachars() {
        assert!(!validate_device_name("foo;rm -rf /"));
        assert!(!validate_device_name("foo$(cmd)"));
        assert!(!validate_device_name("foo|bar"));
        assert!(!validate_device_name("foo bar"));
        assert!(!validate_device_name("foo`cmd`"));
    }

    // ─── validate_format/mode/resolution/dimension ─────────────────────────────

    #[test]
    fn validate_format_valid() {
        assert!(validate_format("pnm").is_ok());
        assert!(validate_format("tiff").is_ok());
        assert!(validate_format("png").is_ok());
        assert!(validate_format("jpeg").is_ok());
    }

    #[test]
    fn validate_format_rejects_unknown() {
        assert!(validate_format("gif").is_err());
        assert!(validate_format("bmp").is_err());
        assert!(validate_format("").is_err());
    }

    #[test]
    fn validate_mode_valid() {
        assert!(validate_mode("lineart").is_ok());
        assert!(validate_mode("gray").is_ok());
        assert!(validate_mode("color").is_ok());
    }

    #[test]
    fn validate_mode_rejects_unknown() {
        assert!(validate_mode("rgb").is_err());
        assert!(validate_mode("").is_err());
    }

    #[test]
    fn validate_resolution_valid() {
        assert!(validate_resolution(1).is_ok());
        assert!(validate_resolution(50).is_ok());
        assert!(validate_resolution(300).is_ok());
        assert!(validate_resolution(9600).is_ok());
    }

    #[test]
    fn validate_resolution_rejects_out_of_range() {
        assert!(validate_resolution(0).is_err());
        assert!(validate_resolution(9601).is_err());
    }

    #[test]
    fn validate_dimension_valid() {
        assert!(validate_dimension(1).is_ok());
        assert!(validate_dimension(215).is_ok());
        assert!(validate_dimension(65535).is_ok());
    }

    #[test]
    fn validate_dimension_rejects_out_of_range() {
        assert!(validate_dimension(0).is_err());
        assert!(validate_dimension(65536).is_err());
    }

    // ─── parse_scanimage_l ─────────────────────────────────────────────────────

    #[test]
    fn parse_scanimage_l_single() {
        let text = "device `epson:libusb:001:002' is a Epson Perfection V39 flatbed scanner\n";
        let v = parse_scanimage_l(text);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].device, "epson:libusb:001:002");
        assert_eq!(v[0].vendor, "Epson");
        assert_eq!(v[0].model, "Perfection V39");
        assert_eq!(v[0].kind, "flatbed scanner");
    }

    #[test]
    fn parse_scanimage_l_multiple() {
        let text = "\
device `epson:libusb:001:002' is a Epson Perfection V39 flatbed scanner
device `hpaio:usb_OfficeJet_5200?serial=ABC123' is a HP OfficeJet 5200 all-in-one
";
        let v = parse_scanimage_l(text);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].device, "epson:libusb:001:002");
        assert_eq!(v[0].vendor, "Epson");
        assert_eq!(v[1].device, "hpaio:usb_OfficeJet_5200?serial=ABC123");
        assert_eq!(v[1].vendor, "HP");
        assert_eq!(v[1].kind, "all-in-one");
    }

    #[test]
    fn parse_scanimage_l_empty() {
        assert!(parse_scanimage_l("").is_empty());
        assert!(parse_scanimage_l("No devices were found\n").is_empty());
    }

    // ─── parse_device_desc ─────────────────────────────────────────────────────

    #[test]
    fn parse_device_desc_flatbed() {
        let (v, m, k) = parse_device_desc("Epson Perfection V39 flatbed scanner");
        assert_eq!(v, "Epson");
        assert_eq!(m, "Perfection V39");
        assert_eq!(k, "flatbed scanner");
    }

    #[test]
    fn parse_device_desc_all_in_one() {
        let (v, m, k) = parse_device_desc("HP OfficeJet 5200 all-in-one");
        assert_eq!(v, "HP");
        assert_eq!(m, "OfficeJet 5200");
        assert_eq!(k, "all-in-one");
    }

    #[test]
    fn parse_device_desc_unknown_kind() {
        let (v, m, k) = parse_device_desc("Canon CanoScan LiDE 400 some weird device");
        assert_eq!(v, "Canon");
        assert_eq!(m, "CanoScan LiDE 400 some weird device");
        assert_eq!(k, "unknown");
    }

    // ─── parse_scanimage_a ─────────────────────────────────────────────────────

    #[test]
    fn parse_scanimage_a_basic() {
        let text = "\
All options specific to device `epson:libusb:001:002'
  Scan mode:
    --mode lineart|gray|color [gray]
        Selects the scan mode (e.g., lineart, gray, and color).
  Geometry:
    -x 0..215.9mm [215.9]
        Width of scan-area.
    --resolution 50..2400dpi [50] (50)
        Sets the resolution of the scan.
";
        let params = parse_scanimage_a("epson:libusb:001:002", text);
        assert_eq!(params.device, "epson:libusb:001:002");
        // 至少解析到 --mode/-x/--resolution
        assert!(params.options.len() >= 3);
        // 找到 --mode 选项
        let mode_opt = params.options.iter().find(|o| o.name == "--mode").unwrap();
        assert_eq!(mode_opt.current, "gray");
        assert_eq!(mode_opt.allowed_values, vec!["lineart", "gray", "color"]);
        // 找到 -x 选项
        let x_opt = params.options.iter().find(|o| o.name == "-x").unwrap();
        assert_eq!(x_opt.current, "215.9");
        assert_eq!(x_opt.min, Some("0".to_string()));
        assert_eq!(x_opt.max, Some("215.9".to_string()));
        // 找到 --resolution 选项
        let res_opt = params.options.iter().find(|o| o.name == "--resolution").unwrap();
        assert_eq!(res_opt.current, "50");
        assert_eq!(res_opt.min, Some("50".to_string()));
        assert_eq!(res_opt.max, Some("2400".to_string()));
        assert_eq!(res_opt.step, Some("50".to_string()));
    }

    #[test]
    fn parse_scanimage_a_empty() {
        let params = parse_scanimage_a("test:001", "");
        assert_eq!(params.device, "test:001");
        assert!(params.options.is_empty());
    }

    // ─── 序列化 ────────────────────────────────────────────────────────────────

    #[test]
    fn scanner_device_serializes_to_json() {
        let d = ScannerDevice {
            device: "epson:libusb:001:002".to_string(),
            kind: "flatbed scanner".to_string(),
            vendor: "Epson".to_string(),
            model: "Perfection V39".to_string(),
        };
        let json = serde_json::to_string(&d).unwrap();
        assert!(json.contains("\"device\":\"epson:libusb:001:002\""));
        assert!(json.contains("\"vendor\":\"Epson\""));
    }

    #[test]
    fn scanner_option_serializes_to_json() {
        let o = ScannerOption {
            name: "--mode".to_string(),
            description: "Scan mode".to_string(),
            current: "gray".to_string(),
            allowed_values: vec!["lineart".to_string(), "gray".to_string(), "color".to_string()],
            min: None,
            max: None,
            step: None,
        };
        let json = serde_json::to_string(&o).unwrap();
        assert!(json.contains("\"name\":\"--mode\""));
        assert!(json.contains("\"current\":\"gray\""));
        assert!(json.contains("lineart"));
    }

    #[test]
    fn scan_result_serializes_to_json() {
        let r = ScanResult {
            device: "epson:001".to_string(),
            output: "/tmp/scan.pnm".to_string(),
            size: 1024,
            success: true,
            error: None,
        };
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"success\":true"));
        assert!(json.contains("\"size\":1024"));
    }

    #[test]
    fn batch_scan_result_serializes_to_json() {
        let r = BatchScanResult {
            device: "epson:001".to_string(),
            results: vec![],
            success_count: 0,
            failure_count: 0,
        };
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"success_count\":0"));
    }

    #[test]
    fn device_params_serializes_to_json() {
        let p = DeviceParams {
            device: "epson:001".to_string(),
            options: vec![],
            raw_output: "raw".to_string(),
        };
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains("\"device\":\"epson:001\""));
    }
}
