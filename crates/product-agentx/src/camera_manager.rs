//! G-1 摄像头服务：agent 工具族 `camera.*` 底层。
//!
//! 让 agent 能：
//! - **列出摄像头**：`v4l2-ctl --list-devices` 解析设备列表；
//! - **查询设备能力**：`v4l2-ctl -d <device> --all` 或 `--info` 解析设备信息；
//! - **枚举格式**：`v4l2-ctl -d <device> --list-formats-ext` 解析支持的格式/分辨率/帧率；
//! - **查询/设置参数**：`v4l2-ctl -d <device> --get-ctrl=<name>` / `--set-ctrl=<name>=<val>`；
//! - **抓帧**：`ffmpeg -f v4l2 -i <device> -frames:v 1 <output>` 单帧抓取；
//! - **录制视频**：`ffmpeg -f v4l2 -i <device> -t <duration> <output>` 时长录制。
//!
//! 设计原则：
//! - 所有 CLI 不可用时返回结构化错误，不 panic；
//! - 解析函数与调用函数分离：解析函数纯函数、可单测；调用函数 spawn CLI；
//! - 安全校验：设备路径（必须 /dev/video*）/输出路径严格校验，防 shell 注入与路径穿越；
//! - 单测通过样本解析实现，不真调 v4l2-ctl/ffmpeg（CI 无摄像头/无 V4L2）。

use std::path::Path;
use std::process::Command;

// ─── 错误 ────────────────────────────────────────────────────────────────────

/// 摄像头/V4L2 错误。
#[derive(Debug, thiserror::Error)]
pub enum CameraError {
    #[error("v4l2-ctl not in PATH (install v4l-utils)")]
    V4l2NotInstalled,
    #[error("ffmpeg not in PATH (install ffmpeg)")]
    FfmpegNotInstalled,
    #[error("permission denied (need root/video group for {0})")]
    PermissionDenied(String),
    #[error("invalid device path `{0}` (must be /dev/videoN)")]
    InvalidDevicePath(String),
    #[error("invalid output path `{0}`")]
    InvalidOutputPath(String),
    #[error("invalid parameter name `{0}`")]
    InvalidParamName(String),
    #[error("invalid parameter value `{0}`")]
    InvalidParamValue(String),
    #[error("invalid duration `{0}` (1-86400 seconds)")]
    InvalidDuration(u64),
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

fn has_v4l2ctl() -> bool {
    Path::new("/usr/bin/v4l2-ctl").exists()
        || Path::new("/bin/v4l2-ctl").exists()
        || which_in_path("v4l2-ctl")
}

fn has_ffmpeg() -> bool {
    Path::new("/usr/bin/ffmpeg").exists()
        || Path::new("/bin/ffmpeg").exists()
        || which_in_path("ffmpeg")
}

/// 校验设备路径：必须形如 `/dev/video0`、`/dev/video1` 等。
pub fn validate_device_path(path: &str) -> Result<(), CameraError> {
    if path.is_empty() || path.len() > 64 {
        return Err(CameraError::InvalidDevicePath(path.to_string()));
    }
    // 必须以 /dev/video 开头
    if !path.starts_with("/dev/video") {
        return Err(CameraError::InvalidDevicePath(path.to_string()));
    }
    // /dev/video 后必须全是数字
    let suffix = &path["/dev/video".len()..];
    if suffix.is_empty() || !suffix.chars().all(|c| c.is_ascii_digit()) {
        return Err(CameraError::InvalidDevicePath(path.to_string()));
    }
    Ok(())
}

/// 校验输出路径：父目录必须存在且为目录。
pub fn validate_output_path(path: &str) -> Result<std::path::PathBuf, CameraError> {
    if path.is_empty() || path.len() > 4096 {
        return Err(CameraError::InvalidOutputPath(path.to_string()));
    }
    let forbidden = [';', '|', '&', '$', '`', '(', ')', '{', '}', '<', '>', '\n', '\r', '"', '\'', '\\', ' '];
    if path.chars().any(|c| forbidden.contains(&c)) {
        return Err(CameraError::InvalidOutputPath(path.to_string()));
    }
    let p = std::path::PathBuf::from(path);
    let parent = p.parent().ok_or_else(|| {
        CameraError::InvalidOutputPath(format!("{} (no parent dir)", path))
    })?;
    if parent.as_os_str().is_empty() {
        return Err(CameraError::InvalidOutputPath(format!(
            "{} (no parent dir)",
            path
        )));
    }
    let canonical_parent = parent.canonicalize().map_err(|e| {
        CameraError::InvalidOutputPath(format!("parent {}: {e}", parent.display()))
    })?;
    if !canonical_parent.is_dir() {
        return Err(CameraError::InvalidOutputPath(format!(
            "{} (parent not a directory)",
            canonical_parent.display()
        )));
    }
    let file_name = p
        .file_name()
        .ok_or_else(|| CameraError::InvalidOutputPath(format!("{} (no file name)", path)))?
        .to_string_lossy()
        .to_string();
    if file_name.is_empty() || file_name == "." || file_name == ".." {
        return Err(CameraError::InvalidOutputPath(format!("{} (invalid file name)", path)));
    }
    Ok(canonical_parent.join(&file_name))
}

/// 校验参数名：仅字母数字/_/.，1-64 字符，禁 shell 元字符。
pub fn validate_param_name(name: &str) -> Result<(), CameraError> {
    if name.is_empty() || name.len() > 64 {
        return Err(CameraError::InvalidParamName(name.to_string()));
    }
    let forbidden = [';', '|', '&', '$', '`', '(', ')', '{', '}', '<', '>', '\n', '\r', '"', '\'', '\\', ' ', '='];
    if name.chars().any(|c| forbidden.contains(&c)) {
        return Err(CameraError::InvalidParamName(name.to_string()));
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') {
        return Err(CameraError::InvalidParamName(name.to_string()));
    }
    Ok(())
}

/// 校验参数值：禁 shell 元字符，≤256 字符。
pub fn validate_param_value(value: &str) -> Result<(), CameraError> {
    if value.is_empty() || value.len() > 256 {
        return Err(CameraError::InvalidParamValue(value.to_string()));
    }
    let forbidden = [';', '|', '&', '$', '`', '(', ')', '{', '}', '<', '>', '\n', '\r', '"', '\'', '\\', ' '];
    if value.chars().any(|c| forbidden.contains(&c)) {
        return Err(CameraError::InvalidParamValue(value.to_string()));
    }
    Ok(())
}

/// 校验时长：1-86400 秒（最多 24 小时）。
pub fn validate_duration(seconds: u64) -> Result<(), CameraError> {
    if seconds == 0 || seconds > 86400 {
        Err(CameraError::InvalidDuration(seconds))
    } else {
        Ok(())
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 数据结构
// ══════════════════════════════════════════════════════════════════════════════

/// 摄像头设备信息。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CameraDevice {
    /// 设备路径（如 `/dev/video0`）。
    pub device: String,
    /// 设备名（如 `USB Camera: USB Camera`）。
    pub name: String,
    /// 关联设备（如同一物理设备的多个 /dev/videoN）。
    pub related_devices: Vec<String>,
}

/// 支持的像素格式。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PixelFormat {
    /// FourCC（如 `MJPG`/`YUYV`/`H264`）。
    pub fourcc: String,
    /// 描述（如 `Motion-JPEG`/`YUYV 4:2:2`）。
    pub description: String,
    /// 支持的分辨率与帧率列表。
    pub frame_sizes: Vec<FrameSize>,
}

/// 分辨率与帧率。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FrameSize {
    pub width: u32,
    pub height: u32,
    /// 支持的帧率（fps）。
    pub frame_rates: Vec<u32>,
}

/// 设备能力（格式列表）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeviceCapabilities {
    pub device: String,
    pub formats: Vec<PixelFormat>,
    pub raw_output: String,
}

/// 参数值（查询结果）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ParamValue {
    pub device: String,
    pub param: String,
    pub value: String,
}

/// 抓帧/录制结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CaptureResult {
    pub device: String,
    /// 输出文件路径。
    pub output: String,
    /// 文件大小（字节）。
    pub size: u64,
    pub success: bool,
    pub error: Option<String>,
}

// ══════════════════════════════════════════════════════════════════════════════
// 解析函数（纯函数·可单测）
// ══════════════════════════════════════════════════════════════════════════════

/// 解析 `v4l2-ctl --list-devices` 输出 → Vec<CameraDevice>。
///
/// 格式示例：
/// ```text
/// USB Camera: USB Camera (usb-0000:00:14.0-1):
///         /dev/video0
///         /dev/video1
///
/// HD Pro Webcam C920 (usb-0000:00:14.0-2):
///         /dev/video2
/// ```
pub fn parse_v4l2_list_devices(text: &str) -> Vec<CameraDevice> {
    let mut devices = Vec::new();
    let mut current_name = String::new();
    let mut current_paths: Vec<String> = Vec::new();

    for line in text.lines() {
        let line = line.trim_end();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            // 段落分隔，flush 当前设备
            if !current_name.is_empty() && !current_paths.is_empty() {
                let primary = current_paths[0].clone();
                let related = current_paths[1..].to_vec();
                devices.push(CameraDevice {
                    device: primary,
                    name: current_name.clone(),
                    related_devices: related,
                });
                current_name.clear();
                current_paths.clear();
            }
            continue;
        }
        if !line.starts_with('\t') && !line.starts_with(' ') {
            // 设备名行（末尾带 `:`）
            // 先 flush 之前的设备
            if !current_name.is_empty() && !current_paths.is_empty() {
                let primary = current_paths[0].clone();
                let related = current_paths[1..].to_vec();
                devices.push(CameraDevice {
                    device: primary,
                    name: current_name.clone(),
                    related_devices: related,
                });
                current_paths.clear();
            }
            // 设备名形如 `USB Camera: USB Camera (usb-0000:00:14.0-1):`
            // 去掉末尾的 `:`
            current_name = trimmed.trim_end_matches(':').to_string();
        } else {
            // 设备路径行（缩进）
            if trimmed.starts_with("/dev/video") {
                current_paths.push(trimmed.to_string());
            }
        }
    }
    // flush 末尾设备
    if !current_name.is_empty() && !current_paths.is_empty() {
        let primary = current_paths[0].clone();
        let related = current_paths[1..].to_vec();
        devices.push(CameraDevice {
            device: primary,
            name: current_name,
            related_devices: related,
        });
    }
    devices
}

/// 解析 `v4l2-ctl -d <device> --list-formats-ext` 输出 → DeviceCapabilities。
///
/// 格式示例：
/// ```text
/// ioctl: VIDIOC_ENUM_FMT
///         Type: Video Capture
///
///         [0]: 'MJPG' (Motion-JPEG, compressed)
///                 Size: Discrete 640x480
///                         Interval: 0.033 s (30.000 fps)
///                         Interval: 0.017 s (60.000 fps)
///                 Size: Discrete 1280x720
///                         Interval: 0.033 s (30.000 fps)
///         [1]: 'YUYV' (YUYV 4:2:2)
///                 Size: Discrete 640x480
///                         Interval: 0.033 s (30.000 fps)
/// ```
pub fn parse_v4l2_list_formats(device: &str, text: &str) -> DeviceCapabilities {
    let mut formats = Vec::new();
    let mut current_format: Option<PixelFormat> = None;
    let mut current_size: Option<FrameSize> = None;

    for line in text.lines() {
        let line = line.trim_end();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // 格式行：`[0]: 'MJPG' (Motion-JPEG, compressed)`
        if trimmed.starts_with('[') && trimmed.contains("]: '") {
            // flush 之前的 size 和 format
            if let Some(mut size) = current_size.take() {
                if size.frame_rates.is_empty() {
                    size.frame_rates.push(30); // 默认 30 fps
                }
                if let Some(fmt) = current_format.as_mut() {
                    fmt.frame_sizes.push(size);
                }
            }
            if let Some(fmt) = current_format.take() {
                formats.push(fmt);
            }
            // 解析新格式
            let fourcc = extract_between(trimmed, '\'', '\'').unwrap_or_default();
            let description = extract_between(trimmed, '(', ')').unwrap_or_default();
            current_format = Some(PixelFormat {
                fourcc,
                description,
                frame_sizes: Vec::new(),
            });
        } else if trimmed.starts_with("Size:") {
            // flush 之前的 size
            if let Some(mut size) = current_size.take() {
                if size.frame_rates.is_empty() {
                    size.frame_rates.push(30);
                }
                if let Some(fmt) = current_format.as_mut() {
                    fmt.frame_sizes.push(size);
                }
            }
            // 解析新尺寸：`Size: Discrete 640x480`
            let wxh = extract_size(trimmed);
            if let Some((w, h)) = wxh {
                current_size = Some(FrameSize {
                    width: w,
                    height: h,
                    frame_rates: Vec::new(),
                });
            }
        } else if trimmed.starts_with("Interval:") {
            // 解析帧率：`Interval: 0.033 s (30.000 fps)`
            let fps = extract_fps(trimmed);
            if let Some(f) = fps {
                if let Some(size) = current_size.as_mut() {
                    size.frame_rates.push(f);
                }
            }
        }
    }
    // flush 末尾
    if let Some(mut size) = current_size.take() {
        if size.frame_rates.is_empty() {
            size.frame_rates.push(30);
        }
        if let Some(fmt) = current_format.as_mut() {
            fmt.frame_sizes.push(size);
        }
    }
    if let Some(fmt) = current_format.take() {
        formats.push(fmt);
    }

    DeviceCapabilities {
        device: device.to_string(),
        formats,
        raw_output: text.to_string(),
    }
}

/// 提取字符串中两个字符之间的内容（首次出现）。
fn extract_between(s: &str, start: char, end: char) -> Option<String> {
    let start_idx = s.find(start)?;
    let after = &s[start_idx + start.len_utf8()..];
    let end_idx = after.find(end)?;
    Some(after[..end_idx].to_string())
}

/// 从 `Size: Discrete 640x480` 提取 (width, height)。
fn extract_size(s: &str) -> Option<(u32, u32)> {
    // 找 WxH 模式
    let mut wxh: Option<(u32, u32)> = None;
    for token in s.split_whitespace() {
        if let Some((w, h)) = token.split_once('x') {
            if let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>()) {
                wxh = Some((w, h));
                break;
            }
        }
    }
    wxh
}

/// 从 `Interval: 0.033 s (30.000 fps)` 提取 fps。
fn extract_fps(s: &str) -> Option<u32> {
    let in_parens = extract_between(s, '(', ')')?;
    // 形如 `30.000 fps`
    let num_str: String = in_parens
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let f: f64 = num_str.parse().ok()?;
    Some(f.round() as u32)
}

/// 解析 `v4l2-ctl --get-ctrl=<name>` 输出 → ParamValue。
///
/// 格式示例：`brightness: 128` 或 `exposure_time_absolute: 156`
pub fn parse_v4l2_get_ctrl(device: &str, param: &str, text: &str) -> ParamValue {
    let mut value = String::new();
    for line in text.lines() {
        let line = line.trim();
        // `param: value`
        if let Some(rest) = line.strip_prefix(&format!("{}:", param)) {
            value = rest.trim().to_string();
            break;
        }
        // 容错：param 名后可能无 `:` 直接是空格
        if let Some(rest) = line.strip_prefix(&format!("{} ", param)) {
            value = rest.trim().to_string();
            break;
        }
    }
    ParamValue {
        device: device.to_string(),
        param: param.to_string(),
        value,
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// CLI 调用函数
// ══════════════════════════════════════════════════════════════════════════════

/// 列出所有摄像头设备（`v4l2-ctl --list-devices`）。
pub fn camera_list() -> Result<Vec<CameraDevice>, CameraError> {
    if !has_v4l2ctl() {
        return Err(CameraError::V4l2NotInstalled);
    }
    let output = Command::new("v4l2-ctl")
        .arg("--list-devices")
        .output()
        .map_err(|e| CameraError::CommandFailed(format!("v4l2-ctl spawn: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(CameraError::PermissionDenied("v4l2-ctl".to_string()));
        }
        return Err(CameraError::CommandFailed(format!(
            "v4l2-ctl --list-devices exit {:?}: {}",
            output.status,
            stderr_str
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    Ok(parse_v4l2_list_devices(&text))
}

/// 查询设备能力（`v4l2-ctl -d <device> --list-formats-ext`）。
pub fn camera_formats(device: &str) -> Result<DeviceCapabilities, CameraError> {
    validate_device_path(device)?;
    if !has_v4l2ctl() {
        return Err(CameraError::V4l2NotInstalled);
    }
    let output = Command::new("v4l2-ctl")
        .args(["-d", device, "--list-formats-ext"])
        .output()
        .map_err(|e| CameraError::CommandFailed(format!("v4l2-ctl spawn: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(CameraError::PermissionDenied(device.to_string()));
        }
        if stderr_str.contains("No such device") || stderr_str.contains("not found") {
            return Err(CameraError::DeviceNotFound(device.to_string()));
        }
        return Err(CameraError::CommandFailed(format!(
            "v4l2-ctl --list-formats-ext exit {:?}: {}",
            output.status,
            stderr_str
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    Ok(parse_v4l2_list_formats(device, &text))
}

/// 查询参数值（`v4l2-ctl -d <device> --get-ctrl=<name>`）。
pub fn camera_get_param(device: &str, param: &str) -> Result<ParamValue, CameraError> {
    validate_device_path(device)?;
    validate_param_name(param)?;
    if !has_v4l2ctl() {
        return Err(CameraError::V4l2NotInstalled);
    }
    let ctrl_arg = format!("--get-ctrl={param}");
    let output = Command::new("v4l2-ctl")
        .args(["-d", device, &ctrl_arg])
        .output()
        .map_err(|e| CameraError::CommandFailed(format!("v4l2-ctl spawn: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(CameraError::PermissionDenied(device.to_string()));
        }
        if stderr_str.contains("No such device") || stderr_str.contains("not found") {
            return Err(CameraError::DeviceNotFound(device.to_string()));
        }
        return Err(CameraError::CommandFailed(format!(
            "v4l2-ctl --get-ctrl exit {:?}: {}",
            output.status,
            stderr_str
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    Ok(parse_v4l2_get_ctrl(device, param, &text))
}

/// 设置参数值（`v4l2-ctl -d <device> --set-ctrl=<name>=<value>`）。
pub fn camera_set_param(
    device: &str,
    param: &str,
    value: &str,
) -> Result<ParamValue, CameraError> {
    validate_device_path(device)?;
    validate_param_name(param)?;
    validate_param_value(value)?;
    if !has_v4l2ctl() {
        return Err(CameraError::V4l2NotInstalled);
    }
    let ctrl_arg = format!("--set-ctrl={param}={value}");
    let output = Command::new("v4l2-ctl")
        .args(["-d", device, &ctrl_arg])
        .output()
        .map_err(|e| CameraError::CommandFailed(format!("v4l2-ctl spawn: {e}")))?;
    if output.status.success() {
        Ok(ParamValue {
            device: device.to_string(),
            param: param.to_string(),
            value: value.to_string(),
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(CameraError::PermissionDenied(device.to_string()));
        }
        if stderr_str.contains("No such device") || stderr_str.contains("not found") {
            return Err(CameraError::DeviceNotFound(device.to_string()));
        }
        Err(CameraError::CommandFailed(format!(
            "v4l2-ctl --set-ctrl exit {:?}: {}",
            output.status,
            stderr_str
        )))
    }
}

/// 抓取单帧到文件（`ffmpeg -f v4l2 -i <device> -frames:v 1 -y <output>`）。
pub fn camera_capture_frame(
    device: &str,
    output_path: &str,
) -> Result<CaptureResult, CameraError> {
    validate_device_path(device)?;
    let canonical_output = validate_output_path(output_path)?;
    if !has_ffmpeg() {
        return Err(CameraError::FfmpegNotInstalled);
    }
    let output_str = canonical_output.to_string_lossy().to_string();
    let output = Command::new("ffmpeg")
        .args([
            "-f", "v4l2",
            "-i", device,
            "-frames:v", "1",
            "-y",  // 覆盖已存在文件
            &output_str,
        ])
        .output()
        .map_err(|e| CameraError::CommandFailed(format!("ffmpeg spawn: {e}")))?;
    if output.status.success() {
        let size = std::fs::metadata(&canonical_output)
            .map(|m| m.len())
            .unwrap_or(0);
        Ok(CaptureResult {
            device: device.to_string(),
            output: canonical_output.to_string_lossy().to_string(),
            size,
            success: true,
            error: None,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(CameraError::PermissionDenied(device.to_string()));
        }
        if stderr_str.contains("No such device") || stderr_str.contains("not found") {
            return Err(CameraError::DeviceNotFound(device.to_string()));
        }
        Ok(CaptureResult {
            device: device.to_string(),
            output: canonical_output.to_string_lossy().to_string(),
            size: 0,
            success: false,
            error: Some(stderr_str.to_string()),
        })
    }
}

/// 录制视频（`ffmpeg -f v4l2 -i <device> -t <duration> -y <output>`）。
pub fn camera_record(
    device: &str,
    output_path: &str,
    duration_seconds: u64,
) -> Result<CaptureResult, CameraError> {
    validate_device_path(device)?;
    let canonical_output = validate_output_path(output_path)?;
    validate_duration(duration_seconds)?;
    if !has_ffmpeg() {
        return Err(CameraError::FfmpegNotInstalled);
    }
    let duration_str = duration_seconds.to_string();
    let output_str = canonical_output.to_string_lossy().to_string();
    let output = Command::new("ffmpeg")
        .args([
            "-f", "v4l2",
            "-i", device,
            "-t", &duration_str,
            "-y",
            &output_str,
        ])
        .output()
        .map_err(|e| CameraError::CommandFailed(format!("ffmpeg spawn: {e}")))?;
    if output.status.success() {
        let size = std::fs::metadata(&canonical_output)
            .map(|m| m.len())
            .unwrap_or(0);
        Ok(CaptureResult {
            device: device.to_string(),
            output: canonical_output.to_string_lossy().to_string(),
            size,
            success: true,
            error: None,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        if stderr_str.contains("Permission denied") || stderr_str.contains("Operation not permitted") {
            return Err(CameraError::PermissionDenied(device.to_string()));
        }
        if stderr_str.contains("No such device") || stderr_str.contains("not found") {
            return Err(CameraError::DeviceNotFound(device.to_string()));
        }
        Ok(CaptureResult {
            device: device.to_string(),
            output: canonical_output.to_string_lossy().to_string(),
            size: 0,
            success: false,
            error: Some(stderr_str.to_string()),
        })
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    // ─── validate_device_path ─────────────────────────────────────────────────

    #[test]
    fn validate_device_path_valid() {
        assert!(validate_device_path("/dev/video0").is_ok());
        assert!(validate_device_path("/dev/video1").is_ok());
        assert!(validate_device_path("/dev/video99").is_ok());
        assert!(validate_device_path("/dev/video255").is_ok());
    }

    #[test]
    fn validate_device_path_rejects_non_dev_video() {
        assert!(validate_device_path("/dev/sda1").is_err());
        assert!(validate_device_path("/home/user/video0").is_err());
        assert!(validate_device_path("video0").is_err());
        assert!(validate_device_path("/dev/video").is_err()); // 无数字
        assert!(validate_device_path("/dev/videoabc").is_err()); // 非数字后缀
    }

    #[test]
    fn validate_device_path_rejects_empty_and_long() {
        assert!(validate_device_path("").is_err());
        assert!(validate_device_path(&format!("/dev/video{}", "1".repeat(60))).is_err());
    }

    #[test]
    fn validate_device_path_rejects_shell_metachars() {
        assert!(validate_device_path("/dev/video0;rm -rf /").is_err());
        assert!(validate_device_path("/dev/video0$(cmd)").is_err());
    }

    // ─── validate_param_name/value ────────────────────────────────────────────

    #[test]
    fn validate_param_name_valid() {
        assert!(validate_param_name("brightness").is_ok());
        assert!(validate_param_name("exposure_time_absolute").is_ok());
        assert!(validate_param_name("white_balance_auto").is_ok());
    }

    #[test]
    fn validate_param_name_rejects_metachars() {
        assert!(validate_param_name("brightness;rm").is_err());
        assert!(validate_param_name("foo=bar").is_err());
        assert!(validate_param_name("foo bar").is_err());
        assert!(validate_param_name("").is_err());
    }

    #[test]
    fn validate_param_value_valid() {
        assert!(validate_param_value("128").is_ok());
        assert!(validate_param_value("0").is_ok());
        assert!(validate_param_value("auto").is_ok());
        assert!(validate_param_value("manual").is_ok());
    }

    #[test]
    fn validate_param_value_rejects_metachars() {
        assert!(validate_param_value("128;rm").is_err());
        assert!(validate_param_value("a b").is_err());
        assert!(validate_param_value("").is_err());
    }

    // ─── validate_duration ────────────────────────────────────────────────────

    #[test]
    fn validate_duration_valid() {
        assert!(validate_duration(1).is_ok());
        assert!(validate_duration(60).is_ok());
        assert!(validate_duration(3600).is_ok());
        assert!(validate_duration(86400).is_ok());
    }

    #[test]
    fn validate_duration_rejects_out_of_range() {
        assert!(validate_duration(0).is_err());
        assert!(validate_duration(86401).is_err());
    }

    // ─── parse_v4l2_list_devices ─────────────────────────────────────────────

    #[test]
    fn parse_v4l2_list_devices_single() {
        let text = "\
USB Camera: USB Camera (usb-0000:00:14.0-1):
\t/dev/video0
\t/dev/video1
";
        let v = parse_v4l2_list_devices(text);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].device, "/dev/video0");
        assert_eq!(v[0].name, "USB Camera: USB Camera (usb-0000:00:14.0-1)");
        assert_eq!(v[0].related_devices, vec!["/dev/video1".to_string()]);
    }

    #[test]
    fn parse_v4l2_list_devices_multiple() {
        let text = "\
USB Camera: USB Camera (usb-0000:00:14.0-1):
\t/dev/video0

HD Pro Webcam C920 (usb-0000:00:14.0-2):
\t/dev/video2
";
        let v = parse_v4l2_list_devices(text);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].device, "/dev/video0");
        assert_eq!(v[1].device, "/dev/video2");
        assert_eq!(v[1].name, "HD Pro Webcam C920 (usb-0000:00:14.0-2)");
        assert!(v[1].related_devices.is_empty());
    }

    #[test]
    fn parse_v4l2_list_devices_empty() {
        assert!(parse_v4l2_list_devices("").is_empty());
        assert!(parse_v4l2_list_devices("No devices\n").is_empty());
    }

    // ─── parse_v4l2_list_formats ─────────────────────────────────────────────

    #[test]
    fn parse_v4l2_list_formats_basic() {
        let text = "\
ioctl: VIDIOC_ENUM_FMT
\tType: Video Capture

\t[0]: 'MJPG' (Motion-JPEG, compressed)
\t\tSize: Discrete 640x480
\t\t\tInterval: 0.033 s (30.000 fps)
\t\t\tInterval: 0.017 s (60.000 fps)
\t\tSize: Discrete 1280x720
\t\t\tInterval: 0.033 s (30.000 fps)
\t[1]: 'YUYV' (YUYV 4:2:2)
\t\tSize: Discrete 640x480
\t\t\tInterval: 0.033 s (30.000 fps)
";
        let caps = parse_v4l2_list_formats("/dev/video0", text);
        assert_eq!(caps.device, "/dev/video0");
        assert_eq!(caps.formats.len(), 2);
        assert_eq!(caps.formats[0].fourcc, "MJPG");
        assert_eq!(caps.formats[0].description, "Motion-JPEG, compressed");
        assert_eq!(caps.formats[0].frame_sizes.len(), 2);
        assert_eq!(caps.formats[0].frame_sizes[0].width, 640);
        assert_eq!(caps.formats[0].frame_sizes[0].height, 480);
        assert_eq!(caps.formats[0].frame_sizes[0].frame_rates, vec![30, 60]);
        assert_eq!(caps.formats[0].frame_sizes[1].width, 1280);
        assert_eq!(caps.formats[0].frame_sizes[1].height, 720);
        assert_eq!(caps.formats[1].fourcc, "YUYV");
        assert_eq!(caps.formats[1].frame_sizes[0].frame_rates, vec![30]);
    }

    #[test]
    fn parse_v4l2_list_formats_empty() {
        let caps = parse_v4l2_list_formats("/dev/video0", "");
        assert_eq!(caps.device, "/dev/video0");
        assert!(caps.formats.is_empty());
    }

    // ─── parse_v4l2_get_ctrl ──────────────────────────────────────────────────

    #[test]
    fn parse_v4l2_get_ctrl_basic() {
        let text = "brightness: 128\n";
        let pv = parse_v4l2_get_ctrl("/dev/video0", "brightness", text);
        assert_eq!(pv.device, "/dev/video0");
        assert_eq!(pv.param, "brightness");
        assert_eq!(pv.value, "128");
    }

    #[test]
    fn parse_v4l2_get_ctrl_no_match() {
        let text = "unknown: 0\n";
        let pv = parse_v4l2_get_ctrl("/dev/video0", "brightness", text);
        assert_eq!(pv.value, "");
    }

    // ─── 辅助函数 ─────────────────────────────────────────────────────────────

    #[test]
    fn extract_between_works() {
        assert_eq!(extract_between("'MJPG'", '\'', '\''), Some("MJPG".to_string()));
        assert_eq!(extract_between("(MJPG)", '(', ')'), Some("MJPG".to_string()));
        assert_eq!(extract_between("nope", '\'', '\''), None);
    }

    #[test]
    fn extract_size_works() {
        assert_eq!(extract_size("Size: Discrete 640x480"), Some((640, 480)));
        assert_eq!(extract_size("Size: Discrete 1280x720"), Some((1280, 720)));
        assert_eq!(extract_size("no size here"), None);
    }

    #[test]
    fn extract_fps_works() {
        assert_eq!(extract_fps("Interval: 0.033 s (30.000 fps)"), Some(30));
        assert_eq!(extract_fps("Interval: 0.017 s (60.000 fps)"), Some(60));
        assert_eq!(extract_fps("no fps here"), None);
    }

    // ─── 序列化 ────────────────────────────────────────────────────────────────

    #[test]
    fn camera_device_serializes_to_json() {
        let d = CameraDevice {
            device: "/dev/video0".to_string(),
            name: "USB Camera".to_string(),
            related_devices: vec!["/dev/video1".to_string()],
        };
        let json = serde_json::to_string(&d).unwrap();
        assert!(json.contains("\"device\":\"/dev/video0\""));
        assert!(json.contains("\"name\":\"USB Camera\""));
    }

    #[test]
    fn pixel_format_serializes_to_json() {
        let f = PixelFormat {
            fourcc: "MJPG".to_string(),
            description: "Motion-JPEG".to_string(),
            frame_sizes: vec![],
        };
        let json = serde_json::to_string(&f).unwrap();
        assert!(json.contains("\"fourcc\":\"MJPG\""));
    }

    #[test]
    fn frame_size_serializes_to_json() {
        let s = FrameSize {
            width: 640,
            height: 480,
            frame_rates: vec![30, 60],
        };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"width\":640"));
        assert!(json.contains("\"frame_rates\":[30,60]"));
    }

    #[test]
    fn capture_result_serializes_to_json() {
        let r = CaptureResult {
            device: "/dev/video0".to_string(),
            output: "/tmp/frame.jpg".to_string(),
            size: 1024,
            success: true,
            error: None,
        };
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"success\":true"));
        assert!(json.contains("\"size\":1024"));
    }

    #[test]
    fn param_value_serializes_to_json() {
        let p = ParamValue {
            device: "/dev/video0".to_string(),
            param: "brightness".to_string(),
            value: "128".to_string(),
        };
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains("\"param\":\"brightness\""));
        assert!(json.contains("\"value\":\"128\""));
    }

    #[test]
    fn device_capabilities_serializes_to_json() {
        let c = DeviceCapabilities {
            device: "/dev/video0".to_string(),
            formats: vec![],
            raw_output: "raw".to_string(),
        };
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains("\"device\":\"/dev/video0\""));
    }
}
