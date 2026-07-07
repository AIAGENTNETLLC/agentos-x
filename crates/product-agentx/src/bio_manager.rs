//! F-4 生物识别（指纹）：agent 工具族 `bio.*` 底层。
//!
//! 让 agent 能：
//! - **列出指纹**：`fprintd-list <user>` 解析该用户已录入的指纹；
//! - **验证指纹**：`fprintd-verify <user>` 触发一次指纹验证并返回匹配结果；
//! - **录入指纹**：`fprintd-enroll <user> -f <finger>` 多阶段录入指纹；
//! - **删除指纹**：`fprintd-delete <user>` 删除用户全部指纹；
//! - **服务状态**：`systemctl is-active fprintd` + 探测设备/驱动状态。
//!
//! 设计原则：
//! - 所有 CLI 不可用时返回结构化错误，不 panic；
//! - 解析函数与调用函数分离：解析函数纯函数、可单测；调用函数 spawn CLI；
//! - 安全校验：用户名（POSIX 兼容）/指纹名严格校验，防 shell 注入；
//! - 单测通过样本解析实现，不真调 fprintd（CI 无指纹设备/无 fprintd）。
//!
//! 注意：
//! - fprintd 是 freedesktop 的 D-Bus 指纹服务，CLI 工具由 `fprintd` 包提供；
//! - 录入/验证过程为交互式（需用户在传感器上多次按压），agent 调用后会阻塞
//!   等待完成（fprintd CLI 默认阻塞到流程结束）；
//! - 录入/验证的实际控制由 agent 触发、由人类完成，agent 仅负责发起与结果回传。

use std::path::Path;
use std::process::Command;

// ─── 错误 ────────────────────────────────────────────────────────────────────

/// 生物识别/fprintd 错误。
#[derive(Debug, thiserror::Error)]
pub enum BioError {
    #[error("fprintd not in PATH (install fprintd)")]
    FprintdNotInstalled,
    #[error("permission denied (need root/polkit for {0})")]
    PermissionDenied(String),
    #[error("invalid username `{0}`")]
    InvalidUsername(String),
    #[error("invalid finger name `{0}`")]
    InvalidFingerName(String),
    #[error("user `{0}` not found")]
    UserNotFound(String),
    #[error("finger `{0}` not enrolled")]
    FingerNotEnrolled(String),
    #[error("enroll failed: {0}")]
    EnrollFailed(String),
    #[error("verify failed: {0}")]
    VerifyFailed(String),
    #[error("no fingerprint device found")]
    DeviceNotFound,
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

fn has_fprintd() -> bool {
    Path::new("/usr/bin/fprintd-list").exists()
        || Path::new("/bin/fprintd-list").exists()
        || which_in_path("fprintd-list")
}

fn has_systemctl() -> bool {
    Path::new("/usr/bin/systemctl").exists()
        || Path::new("/bin/systemctl").exists()
        || which_in_path("systemctl")
}

/// 校验用户名：POSIX 兼容（字母数字/_/-，首字符不为 -），1-32 字符。
pub fn validate_username(name: &str) -> Result<(), BioError> {
    if name.is_empty() || name.len() > 32 {
        return Err(BioError::InvalidUsername(name.to_string()));
    }
    if name.starts_with('-') {
        return Err(BioError::InvalidUsername(name.to_string()));
    }
    // 禁 shell 元字符
    let forbidden = [';', '|', '&', '$', '`', '(', ')', '{', '}', '<', '>', '\n', '\r', '"', '\'', '\\', ' ', '/', ':', '*'];
    if name.chars().any(|c| forbidden.contains(&c)) {
        return Err(BioError::InvalidUsername(name.to_string()));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(BioError::InvalidUsername(name.to_string()));
    }
    Ok(())
}

/// 校验指纹名：字母数字/_/-，1-32 字符。
///
/// 常见 fprintd 指纹名：`left-index-finger`、`right-thumb`、`left-ring-finger` 等。
pub fn validate_finger_name(name: &str) -> Result<(), BioError> {
    if name.is_empty() || name.len() > 32 {
        return Err(BioError::InvalidFingerName(name.to_string()));
    }
    let forbidden = [';', '|', '&', '$', '`', '(', ')', '{', '}', '<', '>', '\n', '\r', '"', '\'', '\\', ' ', '/', ':', '*'];
    if name.chars().any(|c| forbidden.contains(&c)) {
        return Err(BioError::InvalidFingerName(name.to_string()));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(BioError::InvalidFingerName(name.to_string()));
    }
    Ok(())
}

// ══════════════════════════════════════════════════════════════════════════════
// 数据结构
// ══════════════════════════════════════════════════════════════════════════════

/// 单个已录入的指纹。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EnrolledFinger {
    /// 指纹名（如 `left-index-finger`）。
    pub name: String,
    /// 所属设备名（如 `DeviceGeneric` 或 `net.reactivated.Fprint.Device`）。
    pub device: String,
}

/// 用户已录入的指纹列表。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UserFingers {
    /// 用户名。
    pub username: String,
    /// 已录入的指纹列表。
    pub fingers: Vec<EnrolledFinger>,
    /// fprintd-list 原始输出（审计用）。
    pub raw_output: String,
}

/// 验证结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VerifyResult {
    /// 用户名。
    pub username: String,
    /// 是否匹配成功。
    pub matched: bool,
    /// 状态：`match` / `no-match` / `unknown` / `disconnected` / `retry` / `failed`。
    pub status: String,
    /// 错误信息（失败/重试时）。
    pub error: Option<String>,
}

/// 录入结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EnrollResult {
    /// 用户名。
    pub username: String,
    /// 指纹名。
    pub finger: String,
    /// 是否录入成功。
    pub success: bool,
    /// 录入进度（已通过阶段数 / 总阶段数；fprintd 通常为 5 阶段）。
    pub progress: u32,
    /// 错误信息（失败/重试时）。
    pub error: Option<String>,
}

/// 删除结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeleteResult {
    /// 用户名。
    pub username: String,
    /// 删除的指纹数。
    pub deleted_count: usize,
    /// 是否成功。
    pub success: bool,
    /// 错误信息（失败时）。
    pub error: Option<String>,
}

/// fprintd 服务与设备状态。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FprintdStatus {
    /// fprintd 服务是否 active。
    pub service_active: bool,
    /// 探测到的设备名列表（空表示无设备）。
    pub devices: Vec<String>,
    /// 探测到的驱动列表（raw_output 解析·fprintd-list 输出的 device 行）。
    pub drivers: Vec<String>,
}

// ══════════════════════════════════════════════════════════════════════════════
// 解析函数（纯函数·可单测）
// ══════════════════════════════════════════════════════════════════════════════

/// 解析 `fprintd-list <user>` 输出 → UserFingers。
///
/// 格式示例（有指纹）：
/// ```text
/// found 1 devices
/// DeviceGeneric:
/// user1:
/// \tleft-index-finger
/// \tright-index-finger
/// ```
///
/// 格式示例（无指纹）：
/// ```text
/// found 1 devices
/// DeviceGeneric:
/// ```
///
/// 格式示例（无设备）：
/// ```text
/// Impossible to verify: No devices available
/// ```
/// 或
/// ```text
/// list of devices:
/// (none)
/// ```
pub fn parse_fprintd_list(username: &str, text: &str) -> UserFingers {
    let mut fingers: Vec<EnrolledFinger> = Vec::new();
    let mut current_device = String::new();
    let mut current_user_section = false;

    for line in text.lines() {
        let trimmed = line.trim_end();
        let line_stripped = trimmed.trim_start_matches('\t');
        // 设备行：`DeviceGeneric:` 或 `net.reactivated.Fprint.Device:`（末尾冒号，无缩进）
        if !trimmed.is_empty()
            && !trimmed.starts_with('\t')
            && !trimmed.starts_with(' ')
            && trimmed.ends_with(':')
        {
            // 检查是否是用户名行（与 username 匹配）
            let name = trimmed.trim_end_matches(':');
            if name == username {
                current_user_section = true;
                continue;
            }
            // 否则视为设备行
            if !current_user_section {
                current_device = name.to_string();
            } else {
                // 用户区结束（遇到下一个非缩进行）
                current_user_section = false;
                current_device = name.to_string();
            }
            continue;
        }
        // 指纹行：`\t<finger-name>`（缩进 + 非空 = 指纹名）
        if current_user_section && !line_stripped.is_empty() {
            fingers.push(EnrolledFinger {
                name: line_stripped.to_string(),
                device: current_device.clone(),
            });
        }
    }

    UserFingers {
        username: username.to_string(),
        fingers,
        raw_output: text.to_string(),
    }
}

/// 解析 `fprintd-verify` 输出 → VerifyResult。
///
/// 格式示例（匹配）：
/// ```text
/// Verifying user1:
/// verify-match: 1
/// ```
///
/// 格式示例（不匹配）：
/// ```text
/// Verifying user1:
/// verify-no-match: 1
/// ```
///
/// 其它状态：`verify-unknown`、`verify-disconnected`、`verify-retry`、`verify-unknown-error`。
pub fn parse_fprintd_verify(username: &str, text: &str) -> VerifyResult {
    let mut matched = false;
    let mut status = "unknown".to_string();
    let mut error: Option<String> = None;

    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("verify-match") {
            matched = true;
            status = "match".to_string();
        } else if line.starts_with("verify-no-match") {
            matched = false;
            status = "no-match".to_string();
        } else if line.starts_with("verify-disconnected") {
            matched = false;
            status = "disconnected".to_string();
            error = Some("device disconnected".to_string());
        } else if line.starts_with("verify-unknown-error") {
            matched = false;
            status = "unknown".to_string();
            error = Some("unknown error".to_string());
        } else if line.starts_with("verify-retry") {
            matched = false;
            status = "retry".to_string();
            error = Some("retry requested".to_string());
        } else if line.starts_with("verify-unknown") {
            matched = false;
            status = "unknown".to_string();
        } else if line.contains("Impossible to verify") || line.contains("No devices available") {
            matched = false;
            status = "disconnected".to_string();
            error = Some(line.to_string());
        } else if line.contains("Failed to verify") {
            matched = false;
            status = "failed".to_string();
            error = Some(line.to_string());
        }
    }

    VerifyResult {
        username: username.to_string(),
        matched,
        status,
        error,
    }
}

/// 解析 `fprintd-enroll` 输出 → EnrollResult。
///
/// 格式示例（成功）：
/// ```text
/// Enrolling user1:
/// enroll-stage-passed: 1
/// enroll-stage-passed: 2
/// enroll-stage-passed: 3
/// enroll-stage-passed: 4
/// enroll-stage-passed: 5
/// enroll-completed
/// ```
///
/// 格式示例（失败）：
/// ```text
/// Enrolling user1:
/// enroll-stage-passed: 1
/// enroll-failed: 1
/// ```
///
/// 格式示例（重试）：
/// ```text
/// Enrolling user1:
/// enroll-retry: 1
/// ```
pub fn parse_fprintd_enroll(username: &str, finger: &str, text: &str) -> EnrollResult {
    let mut stages_passed: u32 = 0;
    let mut success = false;
    let mut error: Option<String> = None;

    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("enroll-stage-passed:") {
            let rest = rest.trim();
            if let Ok(n) = rest.parse::<u32>() {
                stages_passed = n;
            } else {
                stages_passed += 1;
            }
        } else if line.starts_with("enroll-completed") {
            success = true;
        } else if line.starts_with("enroll-failed") {
            success = false;
            error = Some(format!("enroll failed at stage {}", stages_passed + 1));
        } else if line.starts_with("enroll-retry") {
            error = Some("retry requested".to_string());
        } else if line.contains("Impossible to enroll") || line.contains("No devices available") {
            success = false;
            error = Some(line.to_string());
        } else if line.contains("Failed to enroll") {
            success = false;
            error = Some(line.to_string());
        }
    }

    EnrollResult {
        username: username.to_string(),
        finger: finger.to_string(),
        success,
        progress: stages_passed,
        error,
    }
}

/// 解析 `fprintd-delete` 输出 → DeleteResult。
///
/// 格式示例（成功）：
/// ```text
/// Fingerprints removed for user1 on default
/// ```
///
/// 格式示例（无指纹可删）：
/// ```text
/// Failed to delete fingerprints: No fingerprints exist for user1
/// ```
/// 或非零退出 + stderr 错误。
pub fn parse_fprintd_delete(username: &str, text: &str) -> DeleteResult {
    // 检测 "Fingerprints removed for" → 成功
    let removed_line = text
        .lines()
        .find(|l| l.contains("Fingerprints removed for"));

    if let Some(line) = removed_line {
        // 解析删除数（fprintd 不直接报数·通常删该用户全部指纹·数 = list 时已录入数）
        // 单行成功信息无明确数字，按"成功"标记 + count 未知（设 0·实际由调用方在
        // delete 前先 list 拿到数·或调用后 list 拿到 0）
        let _ = line; // 不解析具体数字
        return DeleteResult {
            username: username.to_string(),
            deleted_count: 0, // fprintd CLI 不返回具体删除数·调用方需 list 比对
            success: true,
            error: None,
        };
    }

    // 失败：无指纹 / 用户不存在 / 设备错误
    let err_msg = text
        .lines()
        .find(|l| {
            l.contains("Failed to delete")
                || l.contains("No fingerprints")
                || l.contains("No devices")
                || l.contains("Impossible")
        })
        .map(|l| l.trim().to_string())
        .unwrap_or_else(|| text.trim().to_string());

    DeleteResult {
        username: username.to_string(),
        deleted_count: 0,
        success: false,
        error: Some(err_msg),
    }
}

/// 解析 `fprintd-list`（无用户参数·探测设备）输出 → 设备名列表。
///
/// 格式示例：
/// ```text
/// list of devices:
/// DeviceGeneric
/// ```
/// 或
/// ```text
/// found 1 devices
/// DeviceGeneric
/// ```
pub fn parse_fprintd_devices(text: &str) -> Vec<String> {
    let mut devices = Vec::new();
    let mut in_device_list = false;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // "list of devices:" 或 "found N devices" → 进入设备列表区
        if trimmed.starts_with("list of devices") || trimmed.starts_with("found ") && trimmed.contains("device") {
            in_device_list = true;
            continue;
        }
        if trimmed == "(none)" {
            in_device_list = false;
            continue;
        }
        if in_device_list {
            // 设备名行（可能带冒号或不带）
            let name = trimmed.trim_end_matches(':');
            if !name.is_empty() && name != "(none)" {
                devices.push(name.to_string());
            }
        }
    }
    devices
}

// ══════════════════════════════════════════════════════════════════════════════
// CLI 调用函数
// ══════════════════════════════════════════════════════════════════════════════

/// 列出用户已录入的指纹（`fprintd-list <user>`）。
pub fn bio_list(username: &str) -> Result<UserFingers, BioError> {
    // 安全校验优先于 CLI 可用性检查（防绕过校验）
    validate_username(username)?;
    if !has_fprintd() {
        return Err(BioError::FprintdNotInstalled);
    }
    let output = Command::new("fprintd-list")
        .arg(username)
        .output()
        .map_err(|e| BioError::CommandFailed(format!("fprintd-list spawn: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    // fprintd-list 即使用户无指纹也返回 0；只在用户不存在或设备错误时返回非零
    if !output.status.success() {
        let stderr_str = stderr.trim();
        if stderr_str.contains("No such user") || stderr_str.contains("user not found") {
            return Err(BioError::UserNotFound(username.to_string()));
        }
        if stderr_str.contains("Permission denied") || stderr_str.contains("Not authorized") {
            return Err(BioError::PermissionDenied("fprintd-list".to_string()));
        }
        return Err(BioError::CommandFailed(format!(
            "fprintd-list exit {:?}: {}",
            output.status, stderr_str
        )));
    }
    Ok(parse_fprintd_list(username, &stdout))
}

/// 验证用户指纹（`fprintd-verify <user>`）。
///
/// 该调用会阻塞等待用户在指纹传感器上按压。
pub fn bio_verify(username: &str) -> Result<VerifyResult, BioError> {
    validate_username(username)?;
    if !has_fprintd() {
        return Err(BioError::FprintdNotInstalled);
    }
    let output = Command::new("fprintd-verify")
        .arg(username)
        .output()
        .map_err(|e| BioError::CommandFailed(format!("fprintd-verify spawn: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    // fprintd-verify 即使 no-match 也可能返回非零；解析 stdout 拿状态
    let result = parse_fprintd_verify(username, &stdout);
    // 失败状态映射错误
    if result.status == "disconnected" {
        return Err(BioError::DeviceNotFound);
    }
    if result.status == "failed" {
        return Err(BioError::VerifyFailed(
            result.error.clone().unwrap_or_default(),
        ));
    }
    // 检查 stderr 的权限错误（不在 stdout 体现）
    let stderr_str = stderr.trim();
    if stderr_str.contains("Permission denied") || stderr_str.contains("Not authorized") {
        return Err(BioError::PermissionDenied("fprintd-verify".to_string()));
    }
    if stderr_str.contains("No such user") || stderr_str.contains("user not found") {
        return Err(BioError::UserNotFound(username.to_string()));
    }
    Ok(result)
}

/// 录入用户指纹（`fprintd-enroll <user> -f <finger>`）。
///
/// 该调用会阻塞等待用户在指纹传感器上多次按压（通常 5 次）。
pub fn bio_enroll(username: &str, finger: &str) -> Result<EnrollResult, BioError> {
    validate_username(username)?;
    validate_finger_name(finger)?;
    if !has_fprintd() {
        return Err(BioError::FprintdNotInstalled);
    }
    let output = Command::new("fprintd-enroll")
        .args([username, "-f", finger])
        .output()
        .map_err(|e| BioError::CommandFailed(format!("fprintd-enroll spawn: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let result = parse_fprintd_enroll(username, finger, &stdout);
    // 设备错误
    if result.status() == "disconnected" || stdout.contains("No devices available") {
        return Err(BioError::DeviceNotFound);
    }
    let stderr_str = stderr.trim();
    if stderr_str.contains("Permission denied") || stderr_str.contains("Not authorized") {
        return Err(BioError::PermissionDenied("fprintd-enroll".to_string()));
    }
    if stderr_str.contains("No such user") || stderr_str.contains("user not found") {
        return Err(BioError::UserNotFound(username.to_string()));
    }
    Ok(result)
}

impl EnrollResult {
    /// 派生状态字符串（用于调用方判断）。
    pub fn status(&self) -> &'static str {
        if self.success {
            "completed"
        } else if self.error.as_deref() == Some("retry requested") {
            "retry"
        } else if self.error.is_some() {
            "failed"
        } else {
            "unknown"
        }
    }
}

/// 删除用户全部指纹（`fprintd-delete <user>`）。
pub fn bio_delete(username: &str) -> Result<DeleteResult, BioError> {
    validate_username(username)?;
    if !has_fprintd() {
        return Err(BioError::FprintdNotInstalled);
    }
    let output = Command::new("fprintd-delete")
        .arg(username)
        .output()
        .map_err(|e| BioError::CommandFailed(format!("fprintd-delete spawn: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let result = parse_fprintd_delete(username, &stdout);
    // 即使无指纹可删也返回结构化结果，不报错（调用方据 success 判断）
    let stderr_str = stderr.trim();
    if stderr_str.contains("Permission denied") || stderr_str.contains("Not authorized") {
        return Err(BioError::PermissionDenied("fprintd-delete".to_string()));
    }
    if stderr_str.contains("No such user") || stderr_str.contains("user not found") {
        return Err(BioError::UserNotFound(username.to_string()));
    }
    Ok(result)
}

/// 查询 fprintd 服务与设备状态。
///
/// - `systemctl is-active fprintd` → 服务是否 active；
/// - `fprintd-list`（无参数）→ 探测设备列表。
pub fn bio_status() -> Result<FprintdStatus, BioError> {
    let mut service_active = false;
    let mut devices: Vec<String> = Vec::new();
    let mut drivers: Vec<String> = Vec::new();

    // 1. 查服务状态
    if has_systemctl() {
        let output = Command::new("systemctl")
            .args(["is-active", "fprintd"])
            .output()
            .map_err(|e| BioError::CommandFailed(format!("systemctl spawn: {e}")))?;
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        service_active = stdout == "active";
    }

    // 2. 探测设备（fprintd-list 无参数列出设备）
    if has_fprintd() {
        let output = Command::new("fprintd-list")
            .output()
            .map_err(|e| BioError::CommandFailed(format!("fprintd-list spawn: {e}")))?;
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        devices = parse_fprintd_devices(&stdout);
        // 驱动名 = 设备名（fprintd CLI 不区分·此处与 devices 一致）
        drivers = devices.clone();
    }

    Ok(FprintdStatus {
        service_active,
        devices,
        drivers,
    })
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    // ─── validate_username ───────────────────────────────────────────────────

    #[test]
    fn validate_username_valid() {
        assert!(validate_username("user1").is_ok());
        assert!(validate_username("root").is_ok());
        assert!(validate_username("alice-admin").is_ok());
        assert!(validate_username("bob_dev").is_ok());
        assert!(validate_username("u").is_ok());
    }

    #[test]
    fn validate_username_rejects_empty() {
        assert!(validate_username("").is_err());
    }

    #[test]
    fn validate_username_rejects_too_long() {
        assert!(validate_username(&"a".repeat(33)).is_err());
    }

    #[test]
    fn validate_username_allows_max_length() {
        assert!(validate_username(&"a".repeat(32)).is_ok());
    }

    #[test]
    fn validate_username_rejects_leading_dash() {
        assert!(validate_username("-foo").is_err());
    }

    #[test]
    fn validate_username_rejects_shell_metachars() {
        assert!(validate_username("foo;rm -rf /").is_err());
        assert!(validate_username("foo$(cmd)").is_err());
        assert!(validate_username("foo bar").is_err());
        assert!(validate_username("foo|bar").is_err());
        assert!(validate_username("foo&bar").is_err());
        assert!(validate_username("foo`bar").is_err());
        assert!(validate_username("foo'bar").is_err());
        assert!(validate_username("foo\"bar").is_err());
        assert!(validate_username("foo\\bar").is_err());
        assert!(validate_username("foo/bar").is_err());
        assert!(validate_username("foo:bar").is_err());
        assert!(validate_username("foo*bar").is_err());
    }

    #[test]
    fn validate_username_rejects_non_ascii() {
        assert!(validate_username("用户1").is_err());
        assert!(validate_username("café").is_err());
    }

    // ─── validate_finger_name ────────────────────────────────────────────────

    #[test]
    fn validate_finger_name_valid() {
        assert!(validate_finger_name("left-index-finger").is_ok());
        assert!(validate_finger_name("right-thumb").is_ok());
        assert!(validate_finger_name("left-ring-finger").is_ok());
        assert!(validate_finger_name("right-pinky").is_ok());
    }

    #[test]
    fn validate_finger_name_rejects_empty() {
        assert!(validate_finger_name("").is_err());
    }

    #[test]
    fn validate_finger_name_rejects_too_long() {
        assert!(validate_finger_name(&"a".repeat(33)).is_err());
    }

    #[test]
    fn validate_finger_name_rejects_shell_metachars() {
        assert!(validate_finger_name("foo;rm").is_err());
        assert!(validate_finger_name("foo bar").is_err());
        assert!(validate_finger_name("foo/bar").is_err());
        assert!(validate_finger_name("foo:bar").is_err());
        assert!(validate_finger_name("foo*bar").is_err());
    }

    // ─── parse_fprintd_list ──────────────────────────────────────────────────

    #[test]
    fn parse_fprintd_list_with_fingers() {
        let text = "\
found 1 devices
DeviceGeneric:
user1:
\tleft-index-finger
\tright-index-finger
";
        let r = parse_fprintd_list("user1", text);
        assert_eq!(r.username, "user1");
        assert_eq!(r.fingers.len(), 2);
        assert_eq!(r.fingers[0].name, "left-index-finger");
        assert_eq!(r.fingers[0].device, "DeviceGeneric");
        assert_eq!(r.fingers[1].name, "right-index-finger");
    }

    #[test]
    fn parse_fprintd_list_no_fingers() {
        let text = "\
found 1 devices
DeviceGeneric:
";
        let r = parse_fprintd_list("user1", text);
        assert_eq!(r.username, "user1");
        assert!(r.fingers.is_empty());
    }

    #[test]
    fn parse_fprintd_list_no_devices() {
        let text = "Impossible to verify: No devices available\n";
        let r = parse_fprintd_list("user1", text);
        assert!(r.fingers.is_empty());
    }

    #[test]
    fn parse_fprintd_list_multiple_devices() {
        let text = "\
found 2 devices
DeviceGeneric:
user1:
\tleft-index-finger
SecondDevice:
";
        let r = parse_fprintd_list("user1", text);
        assert_eq!(r.fingers.len(), 1);
        assert_eq!(r.fingers[0].name, "left-index-finger");
        assert_eq!(r.fingers[0].device, "DeviceGeneric");
    }

    #[test]
    fn parse_fprintd_list_other_user_only() {
        // 输出含其它用户但不含目标用户
        let text = "\
found 1 devices
DeviceGeneric:
user2:
\tleft-thumb
";
        let r = parse_fprintd_list("user1", text);
        assert!(r.fingers.is_empty());
    }

    // ─── parse_fprintd_verify ────────────────────────────────────────────────

    #[test]
    fn parse_fprintd_verify_match() {
        let text = "\
Verifying user1:
verify-match: 1
";
        let r = parse_fprintd_verify("user1", text);
        assert!(r.matched);
        assert_eq!(r.status, "match");
        assert!(r.error.is_none());
    }

    #[test]
    fn parse_fprintd_verify_no_match() {
        let text = "\
Verifying user1:
verify-no-match: 1
";
        let r = parse_fprintd_verify("user1", text);
        assert!(!r.matched);
        assert_eq!(r.status, "no-match");
    }

    #[test]
    fn parse_fprintd_verify_retry() {
        let text = "\
Verifying user1:
verify-retry: 1
";
        let r = parse_fprintd_verify("user1", text);
        assert!(!r.matched);
        assert_eq!(r.status, "retry");
        assert!(r.error.is_some());
    }

    #[test]
    fn parse_fprintd_verify_disconnected() {
        let text = "Impossible to verify: No devices available\n";
        let r = parse_fprintd_verify("user1", text);
        assert!(!r.matched);
        assert_eq!(r.status, "disconnected");
        assert!(r.error.is_some());
    }

    #[test]
    fn parse_fprintd_verify_unknown_error() {
        let text = "verify-unknown-error: 1\n";
        let r = parse_fprintd_verify("user1", text);
        assert!(!r.matched);
        assert_eq!(r.status, "unknown");
        assert!(r.error.is_some());
    }

    #[test]
    fn parse_fprintd_verify_empty() {
        let r = parse_fprintd_verify("user1", "");
        assert!(!r.matched);
        assert_eq!(r.status, "unknown");
    }

    // ─── parse_fprintd_enroll ────────────────────────────────────────────────

    #[test]
    fn parse_fprintd_enroll_success() {
        let text = "\
Enrolling user1:
enroll-stage-passed: 1
enroll-stage-passed: 2
enroll-stage-passed: 3
enroll-stage-passed: 4
enroll-stage-passed: 5
enroll-completed
";
        let r = parse_fprintd_enroll("user1", "left-index-finger", text);
        assert!(r.success);
        assert_eq!(r.progress, 5);
        assert_eq!(r.finger, "left-index-finger");
        assert!(r.error.is_none());
    }

    #[test]
    fn parse_fprintd_enroll_partial_failure() {
        let text = "\
Enrolling user1:
enroll-stage-passed: 1
enroll-stage-passed: 2
enroll-failed: 1
";
        let r = parse_fprintd_enroll("user1", "left-index-finger", text);
        assert!(!r.success);
        assert_eq!(r.progress, 2);
        assert!(r.error.is_some());
    }

    #[test]
    fn parse_fprintd_enroll_retry() {
        let text = "\
Enrolling user1:
enroll-retry: 1
";
        let r = parse_fprintd_enroll("user1", "left-index-finger", text);
        assert!(!r.success);
        assert!(r.error.is_some());
        assert_eq!(r.status(), "retry");
    }

    #[test]
    fn parse_fprintd_enroll_no_device() {
        let text = "Impossible to enroll: No devices available\n";
        let r = parse_fprintd_enroll("user1", "left-index-finger", text);
        assert!(!r.success);
        assert!(r.error.is_some());
    }

    #[test]
    fn parse_fprintd_enroll_empty() {
        let r = parse_fprintd_enroll("user1", "left-index-finger", "");
        assert!(!r.success);
        assert_eq!(r.progress, 0);
        assert_eq!(r.status(), "unknown");
    }

    // ─── parse_fprintd_delete ────────────────────────────────────────────────

    #[test]
    fn parse_fprintd_delete_success() {
        let text = "Fingerprints removed for user1 on default\n";
        let r = parse_fprintd_delete("user1", text);
        assert!(r.success);
        assert!(r.error.is_none());
    }

    #[test]
    fn parse_fprintd_delete_no_fingerprints() {
        let text = "Failed to delete fingerprints: No fingerprints exist for user1\n";
        let r = parse_fprintd_delete("user1", text);
        assert!(!r.success);
        assert!(r.error.is_some());
        assert!(r.error.unwrap().contains("No fingerprints"));
    }

    #[test]
    fn parse_fprintd_delete_empty() {
        let r = parse_fprintd_delete("user1", "");
        assert!(!r.success);
    }

    // ─── parse_fprintd_devices ───────────────────────────────────────────────

    #[test]
    fn parse_fprintd_devices_list_format() {
        let text = "\
list of devices:
DeviceGeneric
";
        let v = parse_fprintd_devices(text);
        assert_eq!(v, vec!["DeviceGeneric".to_string()]);
    }

    #[test]
    fn parse_fprintd_devices_found_format() {
        let text = "\
found 2 devices
DeviceGeneric
SecondDevice
";
        let v = parse_fprintd_devices(text);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0], "DeviceGeneric");
        assert_eq!(v[1], "SecondDevice");
    }

    #[test]
    fn parse_fprintd_devices_none() {
        let text = "\
list of devices:
(none)
";
        let v = parse_fprintd_devices(text);
        assert!(v.is_empty());
    }

    #[test]
    fn parse_fprintd_devices_empty() {
        assert!(parse_fprintd_devices("").is_empty());
    }

    // ─── EnrollResult::status ────────────────────────────────────────────────

    #[test]
    fn enroll_result_status_completed() {
        let r = EnrollResult {
            username: "u".to_string(),
            finger: "f".to_string(),
            success: true,
            progress: 5,
            error: None,
        };
        assert_eq!(r.status(), "completed");
    }

    #[test]
    fn enroll_result_status_failed() {
        let r = EnrollResult {
            username: "u".to_string(),
            finger: "f".to_string(),
            success: false,
            progress: 2,
            error: Some("enroll failed at stage 3".to_string()),
        };
        assert_eq!(r.status(), "failed");
    }

    #[test]
    fn enroll_result_status_retry() {
        let r = EnrollResult {
            username: "u".to_string(),
            finger: "f".to_string(),
            success: false,
            progress: 0,
            error: Some("retry requested".to_string()),
        };
        assert_eq!(r.status(), "retry");
    }

    // ─── 序列化 ───────────────────────────────────────────────────────────────

    #[test]
    fn enrolled_finger_serializes_to_json() {
        let f = EnrolledFinger {
            name: "left-index-finger".to_string(),
            device: "DeviceGeneric".to_string(),
        };
        let json = serde_json::to_string(&f).unwrap();
        assert!(json.contains("\"name\":\"left-index-finger\""));
        assert!(json.contains("\"device\":\"DeviceGeneric\""));
    }

    #[test]
    fn user_fingers_serializes_to_json() {
        let u = UserFingers {
            username: "user1".to_string(),
            fingers: vec![EnrolledFinger {
                name: "left-thumb".to_string(),
                device: "DeviceGeneric".to_string(),
            }],
            raw_output: "raw".to_string(),
        };
        let json = serde_json::to_string(&u).unwrap();
        assert!(json.contains("\"username\":\"user1\""));
        assert!(json.contains("\"left-thumb\""));
    }

    #[test]
    fn verify_result_serializes_to_json() {
        let r = VerifyResult {
            username: "user1".to_string(),
            matched: true,
            status: "match".to_string(),
            error: None,
        };
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"matched\":true"));
        assert!(json.contains("\"status\":\"match\""));
    }

    #[test]
    fn enroll_result_serializes_to_json() {
        let r = EnrollResult {
            username: "user1".to_string(),
            finger: "left-index-finger".to_string(),
            success: true,
            progress: 5,
            error: None,
        };
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"success\":true"));
        assert!(json.contains("\"progress\":5"));
    }

    #[test]
    fn delete_result_serializes_to_json() {
        let r = DeleteResult {
            username: "user1".to_string(),
            deleted_count: 2,
            success: true,
            error: None,
        };
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"deleted_count\":2"));
        assert!(json.contains("\"success\":true"));
    }

    #[test]
    fn fprintd_status_serializes_to_json() {
        let s = FprintdStatus {
            service_active: true,
            devices: vec!["DeviceGeneric".to_string()],
            drivers: vec!["DeviceGeneric".to_string()],
        };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"service_active\":true"));
        assert!(json.contains("\"DeviceGeneric\""));
    }
}
