//! 驱动程序管理：agent 工具族 `driver.*` 底层。
//!
//! 让 agent 能：
//! - **列出已加载模块**：`lsmod` 解析（模块名/大小/引用计数/被依赖列表）；
//! - **枚举可用驱动**：`/lib/modules/$(uname -r)` 递归扫描 `.ko`/`.ko.zst`/`.ko.xz`；
//! - **查询模块详情**：`modinfo <module>`（license/depends/params/vermagic）；
//! - **加载模块**：`modprobe <module> [args]`（需 root·失败返回结构化错误）；
//! - **卸载模块**：`rmmod <module>`（需 root·被引用时拒绝并返回依赖列表）；
//! - **设备-驱动绑定**：写 `/sys/bus/<bus>/drivers/<drv>/bind|unbind`（需 root）；
//! - **firmware 状态**：读 `/sys/class/firmware/*/`（device/loaded/loading/missing）；
//! - **dmesg 设备日志**：`dmesg --time-format=iso` 过滤 driver/device 关键词。
//!
//! 设计原则：
//! - 所有写操作（modprobe/rmmod/bind/unbind）需 root，非 root 返回 `PermissionDenied`；
//! - 模块名严格校验（仅字母数字/_/-，禁 shell 元字符，防注入）；
//! - sysfs 路径严格校验（禁 `../`，防路径穿越）；
//! - `lsmod`/`modinfo` 输出纯解析函数（可单测），CLI 调用函数 spawn；
//! - 单测通过样本解析实现，不真调 CLI（CI 无 root/无真实硬件）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

// ─── 错误 ────────────────────────────────────────────────────────────────────

/// 驱动管理错误。
#[derive(Debug, thiserror::Error)]
pub enum DriverManagerError {
    #[error("kmod tools not in PATH (install kmod package for lsmod/modprobe/rmmod/modinfo)")]
    KmodNotInstalled,
    #[error("dmesg not in PATH")]
    DmesgNotInstalled,
    #[error("permission denied (need root for {0})")]
    PermissionDenied(String),
    #[error("invalid module name `{0}`")]
    InvalidModuleName(String),
    #[error("invalid sysfs path `{0}`")]
    InvalidSysfsPath(String),
    #[error("module `{0}` not found")]
    ModuleNotFound(String),
    #[error("module `{0}` is in use by: {1}")]
    ModuleInUse(String, String),
    #[error("io error: {0}")]
    Io(String),
    #[error("command failed: {0}")]
    CommandFailed(String),
    #[error("parse error: {0}")]
    Parse(String),
}

// ─── 辅助 ────────────────────────────────────────────────────────────────────

/// 检查可执行文件是否在 PATH 中。
fn which_in_path(name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(':') {
            if dir.is_empty() {
                continue;
            }
            let p = PathBuf::from(dir).join(name);
            if p.is_file() {
                if let Ok(meta) = std::fs::metadata(&p) {
                    if meta.permissions().mode() & 0o111 != 0 {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// 校验内核模块名（仅字母数字/_/-，长度 1-128）。
///
/// 防止 shell 元字符注入（`;&|$\`反引号()`<>换行` 等全拒绝）。
pub fn validate_module_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 128 {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// 校验 sysfs 路径组件（bus/driver/device 名）。
///
/// 允许字母数字/_/-/./:（PCI BDF 如 `0000:00:02.0`），
/// 禁止 `/`（防路径穿越）和任何 shell 元字符。
pub fn validate_sysfs_component(name: &str) -> bool {
    if name.is_empty() || name.len() > 256 {
        return false;
    }
    if name.contains("..") || name.contains('/') {
        return false;
    }
    name.chars().all(|c| {
        c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.' || c == ':'
    })
}

/// 获取当前内核版本（`uname -r`）。
fn kernel_release() -> Option<String> {
    let output = Command::new("uname").arg("-r").output().ok()?;
    if output.status.success() {
        Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        None
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 已加载模块（lsmod）
// ══════════════════════════════════════════════════════════════════════════════

/// 已加载内核模块（来自 `lsmod`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoadedModule {
    /// 模块名（如 `i915` / `ext4`）。
    pub name: String,
    /// 模块大小（字节）。
    pub size: u64,
    /// 引用计数。
    pub used_count: u32,
    /// 被哪些模块依赖（模块名列表·可能为空）。
    pub used_by: Vec<String>,
}

/// 解析 `lsmod` 输出。
///
/// 格式：
/// ```text
/// Module                  Size  Used by
/// ext4                  581632  1
/// i915                 1839104  20
/// drm_kms_helper        184320  1 i915
/// ```
pub fn parse_lsmod(text: &str) -> Vec<LoadedModule> {
    let mut out = Vec::new();
    let mut first = true;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if first {
            first = false;
            // 跳过表头 "Module Size Used by"
            if line.starts_with("Module") {
                continue;
            }
        }
        if let Some(mod_) = parse_lsmod_line(line) {
            out.push(mod_);
        }
    }
    out
}

/// 解析单行 `lsmod` 输出。
fn parse_lsmod_line(line: &str) -> Option<LoadedModule> {
    // 字段以空白分隔，但 "Used by" 列可能含空格分隔的多个模块名
    // 格式：<name> <size> <used_count> [used_by_list]
    // used_by_list 可能为空，也可能为 "mod1,mod2,...,N" 或纯数字
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 2 {
        return None;
    }
    let name = parts[0].to_string();
    let size: u64 = parts[1].parse().unwrap_or(0);
    let used_count: u32 = if parts.len() >= 3 {
        parts[2].parse().unwrap_or(0)
    } else {
        0
    };
    // used_by 列：parts[3..] 是逗号分隔的模块名（末尾的数字是引用计数，已跳过）
    // 实际 lsmod 输出：`drm_kms_helper 184320 1 i915`
    // 或 `libcrc32c 16384 2 ext4,xfs`（被 ext4 和 xfs 依赖，引用计数 2）
    let used_by: Vec<String> = if parts.len() >= 4 {
        parts[3..]
            .iter()
            .flat_map(|s| s.split(','))
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect()
    } else {
        Vec::new()
    };
    Some(LoadedModule {
        name,
        size,
        used_count,
        used_by,
    })
}

/// 列出已加载内核模块（`lsmod`）。
pub fn lsmod() -> Result<Vec<LoadedModule>, DriverManagerError> {
    if !which_in_path("lsmod") {
        return Err(DriverManagerError::KmodNotInstalled);
    }
    let output = Command::new("lsmod")
        .output()
        .map_err(|e| DriverManagerError::CommandFailed(format!("lsmod spawn: {e}")))?;
    if !output.status.success() {
        return Err(DriverManagerError::CommandFailed(format!(
            "lsmod exit {}: {}",
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_lsmod(&stdout))
}

// ══════════════════════════════════════════════════════════════════════════════
// 可用模块（/lib/modules/$(uname -r)）
// ══════════════════════════════════════════════════════════════════════════════

/// 可用内核模块（文件系统中的 .ko 文件）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AvailableModule {
    /// 模块名（去 .ko/.ko.zst/.ko.xz 后缀，路径 basename）。
    pub name: String,
    /// 完整路径（如 `/lib/modules/5.15.0/kernel/drivers/gpu/drm/i915/i915.ko`）。
    pub path: String,
    /// 相对 kernel/ 的目录路径（如 `drivers/gpu/drm/i915`）。
    pub category: String,
}

/// 枚举可用内核模块（扫描 `/lib/modules/$(uname -r)/kernel/`）。
pub fn available_modules() -> Result<Vec<AvailableModule>, DriverManagerError> {
    let release = kernel_release().ok_or_else(|| {
        DriverManagerError::CommandFailed("uname -r failed".to_string())
    })?;
    let base = format!("/lib/modules/{release}/kernel");
    let base_path = PathBuf::from(&base);
    if !base_path.is_dir() {
        return Err(DriverManagerError::Io(format!(
            "kernel modules dir not found: {base}"
        )));
    }
    let mut modules = Vec::new();
    scan_ko_files(&base_path, &base, &mut modules)?;
    modules.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(modules)
}

/// 递归扫描目录下的 .ko/.ko.zst/.ko.xz 文件。
fn scan_ko_files(
    dir: &std::path::Path,
    base: &str,
    out: &mut Vec<AvailableModule>,
) -> Result<(), DriverManagerError> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| DriverManagerError::Io(format!("read {}: {e}", dir.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| DriverManagerError::Io(format!("readdir: {e}")))?;
        let path = entry.path();
        let ft = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if ft.is_dir() {
            scan_ko_files(&path, base, out)?;
        } else if ft.is_file() {
            let fname = entry.file_name().to_string_lossy().to_string();
            if let Some(name) = strip_ko_suffix(&fname) {
                let path_str = path.to_string_lossy().to_string();
                // category = 相对 base 的目录路径
                let parent = path.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                let category = if let Some(stripped) = parent.strip_prefix(base) {
                    stripped.trim_start_matches('/').to_string()
                } else {
                    String::new()
                };
                out.push(AvailableModule {
                    name,
                    path: path_str,
                    category,
                });
            }
        }
    }
    Ok(())
}

/// 去除 .ko/.ko.zst/.ko.xz 后缀，返回模块名。
fn strip_ko_suffix(fname: &str) -> Option<String> {
    for suffix in &[".ko.zst", ".ko.xz", ".ko.gz", ".ko"] {
        if let Some(base) = fname.strip_suffix(suffix) {
            return Some(base.to_string());
        }
    }
    None
}

// ══════════════════════════════════════════════════════════════════════════════
// 模块详情（modinfo）
// ══════════════════════════════════════════════════════════════════════════════

/// 模块参数（来自 `modinfo` 的 `parm:` 行）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModuleParam {
    /// 参数名。
    pub name: String,
    /// 参数类型（如 `int` / `charp` / `bool`）。
    pub param_type: String,
    /// 描述（可选）。
    pub description: Option<String>,
}

/// 模块详情（来自 `modinfo`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModuleInfo {
    /// 文件路径（如 `/lib/modules/5.15.0/kernel/drivers/gpu/drm/i915/i915.ko`）。
    pub filename: String,
    /// 模块名（来自 `name:` 字段·可能与查询名不同）。
    pub name: String,
    /// 许可证（如 `GPL` / `GPL and additional rights`）。
    pub license: String,
    /// 描述（可选）。
    pub description: Option<String>,
    /// 作者（可选）。
    pub author: Option<String>,
    /// 版本（可选）。
    pub version: Option<String>,
    /// 源版本哈希（可选）。
    pub srcversion: Option<String>,
    /// 版本魔数（如 `5.15.0 SMP mod_unload modversions`）。
    pub vermagic: String,
    /// 依赖列表（来自 `depends:` 字段·逗号分隔）。
    pub depends: Vec<String>,
    /// 模块参数列表。
    pub params: Vec<ModuleParam>,
}

impl Default for ModuleInfo {
    fn default() -> Self {
        ModuleInfo {
            filename: String::new(),
            name: String::new(),
            license: String::new(),
            description: None,
            author: None,
            version: None,
            srcversion: None,
            vermagic: String::new(),
            depends: Vec::new(),
            params: Vec::new(),
        }
    }
}

/// 解析 `modinfo` 输出。
///
/// 格式（键:值 + parm: 行）：
/// ```text
/// filename:       /lib/modules/.../i915.ko
/// license:        GPL and additional rights
/// description:    Intel Graphics
/// depends:        drm,drm_kms_helper
/// name:           i915
/// vermagic:       5.15.0 SMP mod_unload modversions
/// parm:           enable_fbc:Enable frame buffer compression (int)
/// ```
pub fn parse_modinfo(text: &str) -> ModuleInfo {
    let mut info = ModuleInfo::default();
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.is_empty() {
            continue;
        }
        if let Some(colon) = line.find(':') {
            let key = line[..colon].trim().to_string();
            let val = line[colon + 1..].trim().to_string();
            match key.as_str() {
                "filename" => info.filename = val,
                "name" => info.name = val,
                "license" => info.license = val,
                "description" => info.description = Some(val).filter(|s| !s.is_empty()),
                "author" => info.author = Some(val).filter(|s| !s.is_empty()),
                "version" => info.version = Some(val).filter(|s| !s.is_empty()),
                "srcversion" => info.srcversion = Some(val).filter(|s| !s.is_empty()),
                "vermagic" => info.vermagic = val,
                "depends" => {
                    info.depends = if val.is_empty() {
                        Vec::new()
                    } else {
                        val.split(',').map(|s| s.trim().to_string()).collect()
                    };
                }
                "parm" => {
                    if let Some(p) = parse_parm_line(&val) {
                        info.params.push(p);
                    }
                }
                _ => {}
            }
        }
    }
    info
}

/// 解析 `parm:` 行的值部分。
///
/// 格式：`<name>:<description> (<type>)` 或 `<name>:<description>`
fn parse_parm_line(val: &str) -> Option<ModuleParam> {
    let (name_desc, param_type) = if let Some(open) = val.rfind(" (") {
        if val.ends_with(')') {
            let desc_part = &val[..open];
            let type_part = &val[open + 2..val.len() - 1];
            (desc_part, type_part.to_string())
        } else {
            (val, String::new())
        }
    } else {
        (val, String::new())
    };
    let (name, description) = if let Some(colon) = name_desc.find(':') {
        let n = name_desc[..colon].trim().to_string();
        let d = name_desc[colon + 1..].trim().to_string();
        (n, if d.is_empty() { None } else { Some(d) })
    } else {
        (name_desc.trim().to_string(), None)
    };
    if name.is_empty() {
        return None;
    }
    Some(ModuleParam {
        name,
        param_type,
        description,
    })
}

/// 查询模块详情（`modinfo <module>`）。
pub fn modinfo(module: &str) -> Result<ModuleInfo, DriverManagerError> {
    if !validate_module_name(module) {
        return Err(DriverManagerError::InvalidModuleName(module.to_string()));
    }
    if !which_in_path("modinfo") {
        return Err(DriverManagerError::KmodNotInstalled);
    }
    let output = Command::new("modinfo")
        .arg(module)
        .output()
        .map_err(|e| DriverManagerError::CommandFailed(format!("modinfo spawn: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("not found") || stderr.contains("No such file") {
            return Err(DriverManagerError::ModuleNotFound(module.to_string()));
        }
        return Err(DriverManagerError::CommandFailed(format!(
            "modinfo exit {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_modinfo(&stdout))
}

// ══════════════════════════════════════════════════════════════════════════════
// 加载模块（modprobe）
// ══════════════════════════════════════════════════════════════════════════════

/// 加载结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoadResult {
    /// 模块名。
    pub module: String,
    /// 是否成功。
    pub success: bool,
    /// 是否原本就已加载（modprobe 对已加载模块返回 0·但不算新加载）。
    pub already_loaded: bool,
    /// 错误信息（失败时·不含敏感信息）。
    pub error: Option<String>,
}

/// 加载内核模块（`modprobe <module> [args]`）。
///
/// 需 root。非 root 时返回 `PermissionDenied`。
pub fn modprobe_load(module: &str, args: &[String]) -> Result<LoadResult, DriverManagerError> {
    if !validate_module_name(module) {
        return Err(DriverManagerError::InvalidModuleName(module.to_string()));
    }
    if !which_in_path("modprobe") {
        return Err(DriverManagerError::KmodNotInstalled);
    }
    // 检查是否已加载
    let already_loaded = is_module_loaded(module)?;

    let mut cmd = Command::new("modprobe");
    cmd.arg(module);
    for a in args {
        // 参数校验：禁 shell 元字符（允许 = 数字 字母 _ - . /）
        if !validate_modprobe_arg(a) {
            return Err(DriverManagerError::InvalidModuleName(format!(
                "invalid arg: {a}"
            )));
        }
        cmd.arg(a);
    }
    let output = cmd
        .output()
        .map_err(|e| DriverManagerError::CommandFailed(format!("modprobe spawn: {e}")))?;
    if output.status.success() {
        Ok(LoadResult {
            module: module.to_string(),
            success: true,
            already_loaded,
            error: None,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        // 权限不足
        if stderr_str.contains("Operation not permitted") || stderr_str.contains("Permission denied") {
            return Err(DriverManagerError::PermissionDenied("modprobe".to_string()));
        }
        Ok(LoadResult {
            module: module.to_string(),
            success: false,
            already_loaded,
            error: Some(stderr_str.to_string()),
        })
    }
}

/// 校验 modprobe 参数（键值对如 `enable_fbc=1`）。
fn validate_modprobe_arg(arg: &str) -> bool {
    if arg.is_empty() || arg.len() > 256 {
        return false;
    }
    arg.chars().all(|c| {
        c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.' || c == '/' || c == '='
    })
}

/// 检查模块是否已加载（查 lsmod）。
fn is_module_loaded(module: &str) -> Result<bool, DriverManagerError> {
    let loaded = lsmod()?;
    Ok(loaded.iter().any(|m| m.name == module))
}

// ══════════════════════════════════════════════════════════════════════════════
// 卸载模块（rmmod）
// ══════════════════════════════════════════════════════════════════════════════

/// 卸载结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UnloadResult {
    /// 模块名。
    pub module: String,
    /// 是否成功。
    pub success: bool,
    /// 是否因被引用而失败。
    pub in_use: bool,
    /// 被哪些模块依赖（失败时提供·用于诊断）。
    pub used_by: Vec<String>,
    /// 错误信息（失败时）。
    pub error: Option<String>,
}

/// 卸载内核模块（`rmmod <module>`）。
///
/// 需 root。模块被引用时返回 `in_use=true` + 依赖列表。
pub fn rmmod_unload(module: &str) -> Result<UnloadResult, DriverManagerError> {
    if !validate_module_name(module) {
        return Err(DriverManagerError::InvalidModuleName(module.to_string()));
    }
    if !which_in_path("rmmod") {
        return Err(DriverManagerError::KmodNotInstalled);
    }
    // 先查依赖，用于 in_use 诊断
    let loaded = lsmod()?;
    let mod_info = loaded.iter().find(|m| m.name == module);
    let used_by = mod_info
        .map(|m| m.used_by.clone())
        .unwrap_or_default();

    let output = Command::new("rmmod")
        .arg(module)
        .output()
        .map_err(|e| DriverManagerError::CommandFailed(format!("rmmod spawn: {e}")))?;
    if output.status.success() {
        Ok(UnloadResult {
            module: module.to_string(),
            success: true,
            in_use: false,
            used_by: Vec::new(),
            error: None,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_str = stderr.trim();
        // 权限不足
        if stderr_str.contains("Operation not permitted") || stderr_str.contains("Permission denied") {
            return Err(DriverManagerError::PermissionDenied("rmmod".to_string()));
        }
        // 模块被引用：rmmod: ERROR: Module i915 is in use
        let in_use = stderr_str.contains("is in use");
        Ok(UnloadResult {
            module: module.to_string(),
            success: false,
            in_use,
            used_by: if in_use { used_by } else { Vec::new() },
            error: Some(stderr_str.to_string()),
        })
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 设备-驱动绑定（sysfs bind/unbind）
// ══════════════════════════════════════════════════════════════════════════════

/// 绑定结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BindResult {
    pub bus: String,
    pub driver: String,
    pub device: String,
    pub success: bool,
    pub error: Option<String>,
}

/// 绑定设备到驱动（写 `/sys/bus/<bus>/drivers/<drv>/bind`）。
///
/// 需 root。device 通常是 PCI BDF（如 `0000:00:02.0`）或 USB ID。
pub fn bind_device(
    bus: &str,
    driver: &str,
    device: &str,
) -> Result<BindResult, DriverManagerError> {
    do_bind_unbind(bus, driver, device, "bind")
}

/// 解绑设备（写 `/sys/bus/<bus>/drivers/<drv>/unbind`）。
pub fn unbind_device(
    bus: &str,
    driver: &str,
    device: &str,
) -> Result<BindResult, DriverManagerError> {
    do_bind_unbind(bus, driver, device, "unbind")
}

fn do_bind_unbind(
    bus: &str,
    driver: &str,
    device: &str,
    op: &str,
) -> Result<BindResult, DriverManagerError> {
    if !validate_sysfs_component(bus) {
        return Err(DriverManagerError::InvalidSysfsPath(format!("bus: {bus}")));
    }
    if !validate_sysfs_component(driver) {
        return Err(DriverManagerError::InvalidSysfsPath(format!("driver: {driver}")));
    }
    if !validate_sysfs_component(device) {
        return Err(DriverManagerError::InvalidSysfsPath(format!("device: {device}")));
    }
    let path = format!("/sys/bus/{bus}/drivers/{driver}/{op}");
    let path_check = PathBuf::from(&path);
    // 规范化后必须仍在 /sys/bus 下（防穿越）
    let canonical = path_check
        .parent()
        .and_then(|p| p.canonicalize().ok())
        .ok_or_else(|| DriverManagerError::InvalidSysfsPath(path.clone()))?;
    if !canonical.starts_with("/sys/bus/") {
        return Err(DriverManagerError::InvalidSysfsPath(path));
    }
    if !canonical.is_dir() {
        return Err(DriverManagerError::InvalidSysfsPath(format!(
            "driver dir not found: {}",
            canonical.display()
        )));
    }
    // 写设备名到 bind/unbind 文件
    let result = std::fs::write(&path, device);
    match result {
        Ok(()) => Ok(BindResult {
            bus: bus.to_string(),
            driver: driver.to_string(),
            device: device.to_string(),
            success: true,
            error: None,
        }),
        Err(e) => {
            let err_str = e.to_string();
            if err_str.contains("Permission denied") {
                Err(DriverManagerError::PermissionDenied(op.to_string()))
            } else {
                Ok(BindResult {
                    bus: bus.to_string(),
                    driver: driver.to_string(),
                    device: device.to_string(),
                    success: false,
                    error: Some(err_str),
                })
            }
        }
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// firmware 状态（/sys/class/firmware）
// ══════════════════════════════════════════════════════════════════════════════

/// firmware 加载状态。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FirmwareStatus {
    /// 设备路径名（如 `0000:00:02.0`·来自 `/sys/class/firmware/*/`）。
    pub device: String,
    /// firmware 是否已加载。
    pub loaded: bool,
    /// 是否正在加载中。
    pub loading: bool,
    /// 是否缺少 firmware（加载失败）。
    pub missing: bool,
}

/// 查询 firmware 加载状态（读 `/sys/class/firmware/*/`）。
pub fn firmware_status() -> Result<Vec<FirmwareStatus>, DriverManagerError> {
    let entries = std::fs::read_dir("/sys/class/firmware")
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                DriverManagerError::Io("/sys/class/firmware not found".to_string())
            } else {
                DriverManagerError::Io(format!("read /sys/class/firmware: {e}"))
            }
        })?;
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| DriverManagerError::Io(format!("readdir: {e}")))?;
        let name = entry.file_name().to_string_lossy().to_string();
        let base = entry.path();
        let loaded = read_sysfs_flag(&base, "loading");
        // loaded=true 表示正在加载；加载完成时 loading=0 且 data 文件存在
        let loading = loaded;
        let is_loaded = !loading && base.join("data").exists();
        let missing = !loading && !base.join("data").exists();
        out.push(FirmwareStatus {
            device: name,
            loaded: is_loaded,
            loading,
            missing,
        });
    }
    Ok(out)
}

/// 读 sysfs 标志文件（0/1）。
fn read_sysfs_flag(base: &std::path::Path, name: &str) -> bool {
    std::fs::read_to_string(base.join(name))
        .ok()
        .and_then(|s| s.trim().parse::<u8>().ok())
        .map(|n| n != 0)
        .unwrap_or(false)
}

// ══════════════════════════════════════════════════════════════════════════════
// dmesg 设备日志
// ══════════════════════════════════════════════════════════════════════════════

/// dmesg 日志条目。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DmesgEntry {
    /// 时间戳（如 `0.000000` 或 `2024-01-15T10:30:45,123456+00:00`）。
    pub timestamp: String,
    /// 日志级别（如 `emerg`/`alert`/`crit`/`err`/`warn`/`notice`/`info`/`debug`·可选）。
    pub level: Option<String>,
    /// 消息内容。
    pub message: String,
}

/// 解析 `dmesg` 输出。
///
/// 支持两种格式：
/// - 标准：`[    0.000000] message`
/// - iso：`2024-01-15T10:30:45,123456+00:00 kernel: [    0.000000] message`
pub fn parse_dmesg(text: &str) -> Vec<DmesgEntry> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.is_empty() {
            continue;
        }
        if let Some(entry) = parse_dmesg_line(line) {
            out.push(entry);
        }
    }
    out
}

/// 解析单行 dmesg。
fn parse_dmesg_line(line: &str) -> Option<DmesgEntry> {
    // 标准格式：[    0.000000] message
    // 找到第一个 [ 和对应的 ]
    if let Some(bracket_end) = line.find(']') {
        if line.starts_with('[') {
            let ts = line[1..bracket_end].trim().to_string();
            let msg = line[bracket_end + 1..].trim().to_string();
            return Some(DmesgEntry {
                timestamp: ts,
                level: extract_log_level(&msg),
                message: msg,
            });
        }
    }
    // iso 格式：2024-01-15T10:30:45,123456+00:00 kernel: [    0.000000] message
    // 取 " kernel: " 之后的部分递归解析
    if let Some(kpos) = line.find(" kernel: ") {
        let rest = &line[kpos + " kernel: ".len()..];
        return parse_dmesg_line(rest);
    }
    // 无时间戳的纯消息
    Some(DmesgEntry {
        timestamp: String::new(),
        level: extract_log_level(line),
        message: line.to_string(),
    })
}

/// 从消息中提取日志级别（如 `kernel: [ 0.000000] Linux version...` 不含级别，
/// 但部分 dmesg 输出含 `<6>` 或 `<err>` 前缀）。
fn extract_log_level(msg: &str) -> Option<String> {
    let trimmed = msg.trim_start();
    if trimmed.starts_with('<') {
        if let Some(close) = trimmed.find('>') {
            let level = &trimmed[1..close];
            // 数字级别映射到名称
            let name = match level {
                "0" => "emerg",
                "1" => "alert",
                "2" => "crit",
                "3" => "err",
                "4" => "warn",
                "5" => "notice",
                "6" => "info",
                "7" => "debug",
                other => other,
            };
            return Some(name.to_string());
        }
    }
    None
}

/// 读取 dmesg 并按关键词过滤（`dmesg --time-format=iso`）。
///
/// 过滤匹配 device/driver/module/pci/usb/firmware 等关键词的行。
pub fn dmesg_filtered(filter: &str) -> Result<Vec<DmesgEntry>, DriverManagerError> {
    if !which_in_path("dmesg") {
        return Err(DriverManagerError::DmesgNotInstalled);
    }
    let output = Command::new("dmesg")
        .args(["--time-format=iso"])
        .output()
        .map_err(|e| DriverManagerError::CommandFailed(format!("dmesg spawn: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("Operation not permitted") || stderr.contains("Permission denied") {
            return Err(DriverManagerError::PermissionDenied("dmesg".to_string()));
        }
        return Err(DriverManagerError::CommandFailed(format!(
            "dmesg exit {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let entries = parse_dmesg(&stdout);
    let needle = filter.to_lowercase();
    if needle.is_empty() {
        return Ok(entries);
    }
    Ok(entries
        .into_iter()
        .filter(|e| e.message.to_lowercase().contains(&needle))
        .collect())
}

// ══════════════════════════════════════════════════════════════════════════════
// 驱动包下载安装（HTTPS → 校验 sha256 → 落 /tmp 或指定目录 → 可选 modprobe）
// ══════════════════════════════════════════════════════════════════════════════

/// 下载安装结果。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DriverDownloadInstallResult {
    pub url: String,
    pub dest: String,
    pub sha256_ok: bool,
    pub bytes: u64,
    pub modprobe: Option<LoadResult>,
}

fn validate_https_url(url: &str) -> bool {
    let u = url.trim();
    (u.starts_with("https://") || u.starts_with("http://127.0.0.1") || u.starts_with("http://localhost"))
        && !u.contains(' ')
        && u.len() < 2048
}

/// 从 HTTPS URL 下载驱动/模块文件，可选期望 sha256（64 hex），写入 dest_dir。
/// 若 `modprobe_name` 给出则下载后尝试 `modprobe`（需 root）。
///
/// 主账号门禁由 CLI/API 调用方检查；本函数只做下载与装载。
pub fn download_and_install_driver(
    url: &str,
    dest_dir: &std::path::Path,
    expected_sha256: Option<&str>,
    modprobe_name: Option<&str>,
) -> Result<DriverDownloadInstallResult, DriverManagerError> {
    if !validate_https_url(url) {
        return Err(DriverManagerError::InvalidSysfsPath(format!(
            "invalid download url (need https or loopback): {url}"
        )));
    }
    if let Some(exp) = expected_sha256 {
        if exp.len() != 64 || !exp.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(DriverManagerError::Parse(
                "expected_sha256 must be 64 hex chars".into(),
            ));
        }
    }
    std::fs::create_dir_all(dest_dir).map_err(|e| DriverManagerError::Io(e.to_string()))?;
    let file_name = url
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty() && !s.contains('?'))
        .unwrap_or("driver.bin");
    // 文件名消毒
    let file_name: String = file_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let dest = dest_dir.join(&file_name);
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .redirect(reqwest::redirect::Policy::limited(3))
        .build()
        .map_err(|e| DriverManagerError::CommandFailed(e.to_string()))?;
    let resp = client
        .get(url)
        .send()
        .map_err(|e| DriverManagerError::CommandFailed(format!("download: {e}")))?;
    if !resp.status().is_success() {
        return Err(DriverManagerError::CommandFailed(format!(
            "download HTTP {}",
            resp.status()
        )));
    }
    let bytes = resp
        .bytes()
        .map_err(|e| DriverManagerError::CommandFailed(format!("read body: {e}")))?;
    use sha2::{Digest, Sha256};
    let digest = hex::encode(Sha256::digest(&bytes));
    let sha_ok = match expected_sha256 {
        Some(exp) => digest.eq_ignore_ascii_case(exp),
        None => true,
    };
    if !sha_ok {
        return Err(DriverManagerError::Parse(format!(
            "sha256 mismatch: got {digest}"
        )));
    }
    std::fs::write(&dest, &bytes).map_err(|e| DriverManagerError::Io(e.to_string()))?;
    let modprobe = if let Some(name) = modprobe_name {
        Some(modprobe_load(name, &[])?)
    } else {
        None
    };
    Ok(DriverDownloadInstallResult {
        url: url.to_string(),
        dest: dest.display().to_string(),
        sha256_ok: sha_ok,
        bytes: bytes.len() as u64,
        modprobe,
    })
}

// ══════════════════════════════════════════════════════════════════════════════
// 驱动闭环：diagnose / apt package / ensure
// ══════════════════════════════════════════════════════════════════════════════

/// 单条诊断问题。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DriverIssue {
    /// 类别：pci_no_driver / firmware_missing / dmesg_hint
    pub kind: String,
    pub device: String,
    pub summary: String,
    /// 建议的内核模块名（可空）。
    pub suggested_module: Option<String>,
    /// 建议的 apt 包名（可空）。
    pub suggested_apt_package: Option<String>,
    /// agent 下一步可读动作。
    pub next_steps: Vec<String>,
}

/// 诊断汇总。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DriverDiagnoseReport {
    pub issues: Vec<DriverIssue>,
    pub pci_total: usize,
    pub pci_without_driver: usize,
    pub firmware_missing: usize,
}

/// 解析 `lspci -k`：BDF → (in_use driver, modules 列表)。
pub fn parse_lspci_k_detail(text: &str) -> HashMap<String, (Option<String>, Vec<String>)> {
    let mut map: HashMap<String, (Option<String>, Vec<String>)> = HashMap::new();
    let mut current_bdf: Option<String> = None;
    let mut in_use: Option<String> = None;
    let mut modules: Vec<String> = Vec::new();
    let flush = |map: &mut HashMap<String, (Option<String>, Vec<String>)>,
                 bdf: &Option<String>,
                 in_use: &Option<String>,
                 modules: &Vec<String>| {
        if let Some(b) = bdf {
            map.insert(b.clone(), (in_use.clone(), modules.clone()));
        }
    };
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        if !line.starts_with('\t') && !line.starts_with(' ') {
            flush(&mut map, &current_bdf, &in_use, &modules);
            let bdf = line.split_whitespace().next().unwrap_or("").to_string();
            current_bdf = if bdf.is_empty() { None } else { Some(bdf) };
            in_use = None;
            modules = Vec::new();
            continue;
        }
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Kernel driver in use:") {
            in_use = Some(rest.trim().to_string());
        } else if let Some(rest) = trimmed.strip_prefix("Kernel modules:") {
            modules = rest
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
    }
    flush(&mut map, &current_bdf, &in_use, &modules);
    map
}

fn validate_apt_package_name(name: &str) -> bool {
    let n = name.trim();
    if n.is_empty() || n.len() > 128 {
        return false;
    }
    n.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '+')
        && !n.starts_with('-')
}

/// apt-get install -y（需 root；包名严格校验）。
pub fn apt_install_packages(packages: &[String]) -> Result<serde_json::Value, DriverManagerError> {
    if packages.is_empty() {
        return Err(DriverManagerError::Parse("packages list empty".into()));
    }
    for p in packages {
        if !validate_apt_package_name(p) {
            return Err(DriverManagerError::Parse(format!(
                "invalid apt package name: {p}"
            )));
        }
    }
    if !which_in_path("apt-get") {
        return Err(DriverManagerError::CommandFailed(
            "apt-get not in PATH".into(),
        ));
    }
    let mut cmd = Command::new("apt-get");
    cmd.args(["install", "-y", "--no-install-recommends"]);
    for p in packages {
        cmd.arg(p);
    }
    cmd.env("DEBIAN_FRONTEND", "noninteractive");
    let output = cmd
        .output()
        .map_err(|e| DriverManagerError::CommandFailed(format!("apt-get spawn: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if !output.status.success() {
        let code = output.status.code().unwrap_or(-1);
        if stderr.contains("Permission denied") || stderr.contains("are you root") {
            return Err(DriverManagerError::PermissionDenied("apt-get".into()));
        }
        return Err(DriverManagerError::CommandFailed(format!(
            "apt-get exit {code}: {stderr}"
        )));
    }
    let tail: String = stdout.chars().rev().take(800).collect::<String>().chars().rev().collect();
    Ok(serde_json::json!({
        "packages": packages,
        "success": true,
        "stdout_tail": tail,
    }))
}

/// `ubuntu-drivers devices` 原始文本。
pub fn ubuntu_drivers_devices() -> Result<String, DriverManagerError> {
    if !which_in_path("ubuntu-drivers") {
        return Err(DriverManagerError::CommandFailed(
            "ubuntu-drivers not installed (apt install ubuntu-drivers-common)".into(),
        ));
    }
    let output = Command::new("ubuntu-drivers")
        .arg("devices")
        .output()
        .map_err(|e| DriverManagerError::CommandFailed(format!("ubuntu-drivers spawn: {e}")))?;
    if !output.status.success() {
        return Err(DriverManagerError::CommandFailed(format!(
            "ubuntu-drivers devices exit {}: {}",
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// `ubuntu-drivers autoinstall`（需 root + 网络）。
pub fn ubuntu_drivers_autoinstall() -> Result<serde_json::Value, DriverManagerError> {
    if !which_in_path("ubuntu-drivers") {
        return Err(DriverManagerError::CommandFailed(
            "ubuntu-drivers not installed (apt install ubuntu-drivers-common)".into(),
        ));
    }
    let output = Command::new("ubuntu-drivers")
        .arg("autoinstall")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .output()
        .map_err(|e| DriverManagerError::CommandFailed(format!("ubuntu-drivers spawn: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if !output.status.success() {
        let code = output.status.code().unwrap_or(-1);
        if stderr.to_lowercase().contains("permission") {
            return Err(DriverManagerError::PermissionDenied(
                "ubuntu-drivers autoinstall".into(),
            ));
        }
        return Err(DriverManagerError::CommandFailed(format!(
            "ubuntu-drivers autoinstall exit {code}: {stderr}"
        )));
    }
    Ok(serde_json::json!({
        "success": true,
        "stdout": stdout,
        "stderr": stderr,
        "note": "reboot may be required for proprietary drivers",
    }))
}

/// 诊断：PCI 无驱动、firmware 缺失、dmesg 线索。
pub fn diagnose_drivers() -> Result<DriverDiagnoseReport, DriverManagerError> {
    let mut issues: Vec<DriverIssue> = Vec::new();
    let mut pci_total = 0usize;
    let mut pci_without = 0usize;
    let mut lspci_k_text = String::new();

    if which_in_path("lspci") {
        if let Ok(out) = Command::new("lspci").arg("-k").output() {
            if out.status.success() {
                lspci_k_text = String::from_utf8_lossy(&out.stdout).to_string();
                let detail = parse_lspci_k_detail(&lspci_k_text);
                pci_total = detail.len();
                for (bdf, (in_use, modules)) in detail {
                    if in_use.is_some() {
                        continue;
                    }
                    if modules.is_empty() {
                        let is_bridge = lspci_k_text.lines().any(|l| {
                            l.starts_with(&bdf)
                                && (l.contains("Host bridge")
                                    || l.contains("PCI bridge")
                                    || l.contains("ISA bridge"))
                        });
                        if is_bridge {
                            continue;
                        }
                    }
                    pci_without += 1;
                    let suggested = modules.first().cloned();
                    let mut next = vec![
                        "try driver.load with suggested_module if present".into(),
                        "or driver.install mode=apt packages=[\"linux-firmware\"]".into(),
                        "or driver.install mode=ubuntu-drivers".into(),
                    ];
                    if let Some(ref m) = suggested {
                        next.insert(0, format!("driver.load module={m}"));
                    }
                    issues.push(DriverIssue {
                        kind: "pci_no_driver".into(),
                        device: bdf.clone(),
                        summary: format!(
                            "PCI {bdf} has no Kernel driver in use; modules={modules:?}"
                        ),
                        suggested_module: suggested,
                        suggested_apt_package: Some("linux-firmware".into()),
                        next_steps: next,
                    });
                }
            }
        }
    }

    let mut firmware_missing = 0usize;
    if let Ok(fw) = firmware_status() {
        for f in fw {
            if f.missing {
                firmware_missing += 1;
                issues.push(DriverIssue {
                    kind: "firmware_missing".into(),
                    device: f.device.clone(),
                    summary: format!("firmware missing for {}", f.device),
                    suggested_module: None,
                    suggested_apt_package: Some("linux-firmware".into()),
                    next_steps: vec![
                        "driver.install mode=apt packages=[\"linux-firmware\"]".into(),
                        "reboot or rebind device after firmware install".into(),
                    ],
                });
            }
        }
    }

    if let Ok(entries) = dmesg_filtered("firmware") {
        for e in entries.into_iter().take(12) {
            let msg = e.message.to_lowercase();
            if msg.contains("failed")
                || msg.contains("unable")
                || msg.contains("not found")
                || msg.contains("error")
            {
                issues.push(DriverIssue {
                    kind: "dmesg_hint".into(),
                    device: "kernel".into(),
                    summary: e.message.chars().take(200).collect(),
                    suggested_module: None,
                    suggested_apt_package: Some("linux-firmware".into()),
                    next_steps: vec![
                        "review driver.dmesg filter=firmware".into(),
                        "driver.install mode=apt packages=[\"linux-firmware\"]".into(),
                    ],
                });
            }
        }
    }

    Ok(DriverDiagnoseReport {
        issues,
        pci_total,
        pci_without_driver: pci_without,
        firmware_missing,
    })
}

/// ensure：对 diagnose 建议的模块尝试 modprobe。
pub fn ensure_drivers() -> Result<serde_json::Value, DriverManagerError> {
    let report = diagnose_drivers()?;
    let mut actions: Vec<serde_json::Value> = Vec::new();
    let mut tried: std::collections::HashSet<String> = std::collections::HashSet::new();
    for issue in &report.issues {
        if let Some(ref m) = issue.suggested_module {
            if !tried.insert(m.clone()) {
                continue;
            }
            match modprobe_load(m, &[]) {
                Ok(r) => actions.push(serde_json::json!({
                    "action": "modprobe",
                    "module": m,
                    "result": r,
                })),
                Err(e) => actions.push(serde_json::json!({
                    "action": "modprobe",
                    "module": m,
                    "error": e.to_string(),
                })),
            }
        }
    }
    Ok(serde_json::json!({
        "diagnose": report,
        "actions": actions,
        "remaining_hint": "If still broken: driver.install mode=apt packages=[\"linux-firmware\"] | mode=ubuntu-drivers | mode=download url=... sha256=...",
    }))
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    // ─── validate_module_name ─────────────────────────────────────────────────

    #[test]
    fn validate_module_name_valid() {
        assert!(validate_module_name("i915"));
        assert!(validate_module_name("ext4"));
        assert!(validate_module_name("drm_kms_helper"));
        assert!(validate_module_name("usb-storage"));
        assert!(validate_module_name("nvme_core"));
    }

    #[test]
    fn validate_module_name_rejects_empty() {
        assert!(!validate_module_name(""));
    }

    #[test]
    fn validate_module_name_rejects_shell_metachars() {
        assert!(!validate_module_name("foo;rm -rf /"));
        assert!(!validate_module_name("foo&bar"));
        assert!(!validate_module_name("foo|bar"));
        assert!(!validate_module_name("foo$bar"));
        assert!(!validate_module_name("foo`bar`"));
        assert!(!validate_module_name("foo(bar)"));
        assert!(!validate_module_name("foo<bar>"));
        assert!(!validate_module_name("foo\nbar"));
        assert!(!validate_module_name("foo\\bar"));
    }

    #[test]
    fn validate_module_name_rejects_too_long() {
        assert!(!validate_module_name(&"a".repeat(129)));
        assert!(validate_module_name(&"a".repeat(128)));
    }

    #[test]
    fn validate_module_name_allows_dots() {
        // 模块名通常不含 .，但 modinfo 参数可能含 .（如 modname.param=val）
        // validate_module_name 本身用于模块名，不允许 .
        assert!(!validate_module_name("foo.bar"));
    }

    // ─── validate_sysfs_component ─────────────────────────────────────────────

    #[test]
    fn validate_sysfs_component_valid() {
        assert!(validate_sysfs_component("pci"));
        assert!(validate_sysfs_component("i915"));
        assert!(validate_sysfs_component("0000:00:02.0"));
        assert!(validate_sysfs_component("usb-storage"));
        assert!(validate_sysfs_component("usbcore"));
    }

    #[test]
    fn validate_sysfs_component_rejects_traversal() {
        assert!(!validate_sysfs_component("../etc"));
        assert!(!validate_sysfs_component("foo/../bar"));
        assert!(!validate_sysfs_component("foo/bar"));
    }

    #[test]
    fn validate_sysfs_component_rejects_metachars() {
        assert!(!validate_sysfs_component("foo;rm"));
        assert!(!validate_sysfs_component("foo$bar"));
        assert!(!validate_sysfs_component("foo bar"));
    }

    #[test]
    fn validate_sysfs_component_rejects_empty() {
        assert!(!validate_sysfs_component(""));
        assert!(!validate_sysfs_component(&"a".repeat(257)));
    }

    // ─── parse_lsmod ──────────────────────────────────────────────────────────

    #[test]
    fn parse_lsmod_basic() {
        let sample = "Module                  Size  Used by\n\
ext4                  581632  1\n\
i915                 1839104  20\n\
drm_kms_helper        184320  1 i915\n\
libcrc32c             16384  2 ext4,xfs\n";
        let mods = parse_lsmod(sample);
        assert_eq!(mods.len(), 4);
        assert_eq!(mods[0].name, "ext4");
        assert_eq!(mods[0].size, 581632);
        assert_eq!(mods[0].used_count, 1);
        assert!(mods[0].used_by.is_empty());

        assert_eq!(mods[1].name, "i915");
        assert_eq!(mods[1].used_count, 20);

        assert_eq!(mods[2].name, "drm_kms_helper");
        assert_eq!(mods[2].used_count, 1);
        assert_eq!(mods[2].used_by, vec!["i915"]);

        assert_eq!(mods[3].name, "libcrc32c");
        assert_eq!(mods[3].used_by, vec!["ext4", "xfs"]);
    }

    #[test]
    fn parse_lsmod_empty() {
        assert!(parse_lsmod("").is_empty());
        assert!(parse_lsmod("Module  Size  Used by").is_empty());
    }

    #[test]
    fn parse_lsmod_no_header() {
        // 无表头直接数据
        let sample = "ext4 581632 1\n";
        let mods = parse_lsmod(sample);
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].name, "ext4");
    }

    #[test]
    fn parse_lsmod_line_too_few_fields() {
        assert!(parse_lsmod_line("only_one_field").is_none());
    }

    #[test]
    fn parse_lsmod_invalid_size() {
        let mods = parse_lsmod("foo notanumber 0\n");
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].size, 0); // 解析失败兜底 0
    }

    // ─── parse_modinfo ────────────────────────────────────────────────────────

    #[test]
    fn parse_modinfo_basic() {
        let sample = "filename:       /lib/modules/5.15.0/kernel/drivers/gpu/drm/i915/i915.ko\n\
license:        GPL and additional rights\n\
description:    Intel Graphics\n\
author:         Intel Corporation\n\
version:        5.15.0\n\
srcversion:     ABC123DEF\n\
depends:        drm,drm_kms_helper\n\
retpoline:      Y\n\
intree:         Y\n\
name:           i915\n\
vermagic:       5.15.0 SMP mod_unload modversions\n\
parm:           enable_fbc:Enable frame buffer compression (int)\n\
parm:           enable_ppgtt:Enable PPGTT (int)\n";
        let info = parse_modinfo(sample);
        assert_eq!(info.filename, "/lib/modules/5.15.0/kernel/drivers/gpu/drm/i915/i915.ko");
        assert_eq!(info.name, "i915");
        assert_eq!(info.license, "GPL and additional rights");
        assert_eq!(info.description.as_deref(), Some("Intel Graphics"));
        assert_eq!(info.author.as_deref(), Some("Intel Corporation"));
        assert_eq!(info.version.as_deref(), Some("5.15.0"));
        assert_eq!(info.srcversion.as_deref(), Some("ABC123DEF"));
        assert_eq!(info.vermagic, "5.15.0 SMP mod_unload modversions");
        assert_eq!(info.depends, vec!["drm", "drm_kms_helper"]);
        assert_eq!(info.params.len(), 2);
        assert_eq!(info.params[0].name, "enable_fbc");
        assert_eq!(info.params[0].param_type, "int");
        assert_eq!(info.params[0].description.as_deref(), Some("Enable frame buffer compression"));
    }

    #[test]
    fn parse_modinfo_empty() {
        let info = parse_modinfo("");
        assert_eq!(info.name, "");
        assert_eq!(info.license, "");
        assert!(info.depends.is_empty());
        assert!(info.params.is_empty());
    }

    #[test]
    fn parse_modinfo_no_depends() {
        let sample = "filename: /lib/modules/.../foo.ko\nlicense: GPL\nname: foo\ndepends: \nvermagic: 5.15.0\n";
        let info = parse_modinfo(sample);
        assert_eq!(info.depends, Vec::<String>::new());
    }

    #[test]
    fn parse_modinfo_no_params() {
        let sample = "filename: /lib/modules/.../foo.ko\nlicense: GPL\nname: foo\nvermagic: 5.15.0\n";
        let info = parse_modinfo(sample);
        assert!(info.params.is_empty());
    }

    #[test]
    fn parse_modinfo_param_no_type() {
        let sample = "parm:           enable:Enable feature\n";
        let info = parse_modinfo(sample);
        assert_eq!(info.params.len(), 1);
        assert_eq!(info.params[0].name, "enable");
        assert_eq!(info.params[0].param_type, "");
        assert_eq!(info.params[0].description.as_deref(), Some("Enable feature"));
    }

    #[test]
    fn parse_modinfo_param_no_description() {
        let sample = "parm:           enable_flag (bool)\n";
        let info = parse_modinfo(sample);
        assert_eq!(info.params.len(), 1);
        assert_eq!(info.params[0].name, "enable_flag");
        assert_eq!(info.params[0].param_type, "bool");
        assert_eq!(info.params[0].description, None);
    }

    // ─── parse_parm_line ──────────────────────────────────────────────────────

    #[test]
    fn parse_parm_line_with_type_and_desc() {
        let p = parse_parm_line("enable_fbc:Enable frame buffer compression (int)").unwrap();
        assert_eq!(p.name, "enable_fbc");
        assert_eq!(p.param_type, "int");
        assert_eq!(p.description.as_deref(), Some("Enable frame buffer compression"));
    }

    #[test]
    fn parse_parm_line_no_type() {
        let p = parse_parm_line("debug:Debug level").unwrap();
        assert_eq!(p.name, "debug");
        assert_eq!(p.param_type, "");
        assert_eq!(p.description.as_deref(), Some("Debug level"));
    }

    #[test]
    fn parse_parm_line_empty_name() {
        assert!(parse_parm_line("").is_none());
        assert!(parse_parm_line(":only desc").is_none()); // 空名
    }

    // ─── strip_ko_suffix ──────────────────────────────────────────────────────

    #[test]
    fn strip_ko_suffix_basic() {
        assert_eq!(strip_ko_suffix("i915.ko"), Some("i915".to_string()));
        assert_eq!(strip_ko_suffix("ext4.ko"), Some("ext4".to_string()));
    }

    #[test]
    fn strip_ko_suffix_compressed() {
        assert_eq!(strip_ko_suffix("i915.ko.zst"), Some("i915".to_string()));
        assert_eq!(strip_ko_suffix("ext4.ko.xz"), Some("ext4".to_string()));
        assert_eq!(strip_ko_suffix("foo.ko.gz"), Some("foo".to_string()));
    }

    #[test]
    fn strip_ko_suffix_no_match() {
        assert_eq!(strip_ko_suffix("not_a_module.txt"), None);
        assert_eq!(strip_ko_suffix("README"), None);
    }

    // ─── validate_modprobe_arg ────────────────────────────────────────────────

    #[test]
    fn validate_modprobe_arg_valid() {
        assert!(validate_modprobe_arg("enable_fbc=1"));
        assert!(validate_modprobe_arg("debug=2"));
        assert!(validate_modprobe_arg("mode=auto"));
        assert!(validate_modprobe_arg("param.value=foo"));
    }

    #[test]
    fn validate_modprobe_arg_rejects_metachars() {
        assert!(!validate_modprobe_arg("foo;rm -rf /"));
        assert!(!validate_modprobe_arg("foo$(evil)"));
        assert!(!validate_modprobe_arg("foo bar")); // 空格
        assert!(!validate_modprobe_arg(""));
    }

    #[test]
    fn validate_modprobe_arg_allows_slash() {
        // 路径型参数允许 /
        assert!(validate_modprobe_arg("firmware_path=/lib/firmware/foo"));
    }

    #[test]
    fn parse_lspci_k_detail_no_driver() {
        let sample = "01:00.0 Network controller: Example WiFi\n\
\tSubsystem: Example\n\
\tKernel modules: iwlwifi\n\
00:02.0 VGA compatible controller: Intel\n\
\tKernel driver in use: i915\n\
\tKernel modules: i915\n";
        let map = parse_lspci_k_detail(sample);
        assert_eq!(map.get("01:00.0").unwrap().0, None);
        assert_eq!(map.get("01:00.0").unwrap().1, vec!["iwlwifi".to_string()]);
        assert_eq!(map.get("00:02.0").unwrap().0.as_deref(), Some("i915"));
    }

    #[test]
    fn validate_apt_package_name_ok() {
        assert!(validate_apt_package_name("linux-firmware"));
        assert!(validate_apt_package_name("nvidia-driver-535"));
        assert!(!validate_apt_package_name("foo;rm"));
        assert!(!validate_apt_package_name("../etc"));
        assert!(!validate_apt_package_name(""));
    }

    // ─── parse_dmesg ──────────────────────────────────────────────────────────

    #[test]
    fn parse_dmesg_standard_format() {
        let sample = "[    0.000000] Linux version 5.15.0\n\
[    0.000123] Command line: BOOT_IMAGE=/vmlinuz\n\
[    1.234567] i915: Intel Graphics\n";
        let entries = parse_dmesg(sample);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].timestamp, "0.000000");
        assert!(entries[0].message.contains("Linux version"));
        assert_eq!(entries[1].timestamp, "0.000123");
        assert_eq!(entries[2].timestamp, "1.234567");
        assert!(entries[2].message.contains("i915"));
    }

    #[test]
    fn parse_dmesg_iso_format() {
        let sample = "2024-01-15T10:30:45,123456+00:00 kernel: [    0.000000] Linux version\n";
        let entries = parse_dmesg(sample);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].timestamp, "0.000000");
        assert!(entries[0].message.contains("Linux version"));
    }

    #[test]
    fn parse_dmesg_with_level_prefix() {
        let sample = "[    0.000000] <6>i915: info message\n\
[    0.000001] <3>i915: error message\n";
        let entries = parse_dmesg(sample);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].level.as_deref(), Some("info"));
        assert_eq!(entries[1].level.as_deref(), Some("err"));
    }

    #[test]
    fn parse_dmesg_empty() {
        assert!(parse_dmesg("").is_empty());
        assert!(parse_dmesg("\n\n").is_empty());
    }

    #[test]
    fn parse_dmesg_plain_message() {
        let entries = parse_dmesg("just a message without timestamp");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].timestamp, "");
        assert_eq!(entries[0].message, "just a message without timestamp");
    }

    // ─── extract_log_level ────────────────────────────────────────────────────

    #[test]
    fn extract_log_level_numeric() {
        assert_eq!(extract_log_level("<0>msg").as_deref(), Some("emerg"));
        assert_eq!(extract_log_level("<3>msg").as_deref(), Some("err"));
        assert_eq!(extract_log_level("<6>msg").as_deref(), Some("info"));
        assert_eq!(extract_log_level("<7>msg").as_deref(), Some("debug"));
    }

    #[test]
    fn extract_log_level_none() {
        assert_eq!(extract_log_level("no level prefix"), None);
        assert_eq!(extract_log_level(""), None);
    }

    // ─── LoadedModule 序列化 ──────────────────────────────────────────────────

    #[test]
    fn loaded_module_serializes_to_json() {
        let m = LoadedModule {
            name: "i915".to_string(),
            size: 1839104,
            used_count: 20,
            used_by: vec!["drm_kms_helper".to_string()],
        };
        let json = serde_json::to_string(&m).unwrap();
        assert!(json.contains("\"name\":\"i915\""));
        assert!(json.contains("\"size\":1839104"));
        assert!(json.contains("\"used_count\":20"));
    }

    // ─── ModuleInfo default ───────────────────────────────────────────────────

    #[test]
    fn module_info_default() {
        let info = ModuleInfo::default();
        assert_eq!(info.name, "");
        assert_eq!(info.license, "");
        assert!(info.params.is_empty());
        assert!(info.depends.is_empty());
    }

    // ─── BindResult / UnloadResult / LoadResult / FirmwareStatus 序列化 ───────

    #[test]
    fn bind_result_serializes() {
        let r = BindResult {
            bus: "pci".to_string(),
            driver: "i915".to_string(),
            device: "0000:00:02.0".to_string(),
            success: true,
            error: None,
        };
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"bus\":\"pci\""));
        assert!(json.contains("\"driver\":\"i915\""));
    }

    #[test]
    fn load_result_serializes() {
        let r = LoadResult {
            module: "ext4".to_string(),
            success: true,
            already_loaded: false,
            error: None,
        };
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"module\":\"ext4\""));
        assert!(json.contains("\"already_loaded\":false"));
    }

    #[test]
    fn unload_result_with_in_use() {
        let r = UnloadResult {
            module: "i915".to_string(),
            success: false,
            in_use: true,
            used_by: vec!["drm_kms_helper".to_string()],
            error: Some("Module i915 is in use".to_string()),
        };
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"in_use\":true"));
        assert!(json.contains("\"used_by\":[\"drm_kms_helper\"]"));
    }

    #[test]
    fn firmware_status_serializes() {
        let f = FirmwareStatus {
            device: "0000:00:02.0".to_string(),
            loaded: true,
            loading: false,
            missing: false,
        };
        let json = serde_json::to_string(&f).unwrap();
        assert!(json.contains("\"loaded\":true"));
        assert!(json.contains("\"loading\":false"));
    }

    #[test]
    fn dmesg_entry_serializes() {
        let e = DmesgEntry {
            timestamp: "0.000000".to_string(),
            level: Some("info".to_string()),
            message: "Linux version".to_string(),
        };
        let json = serde_json::to_string(&e).unwrap();
        assert!(json.contains("\"timestamp\":\"0.000000\""));
        assert!(json.contains("\"level\":\"info\""));
    }

    // ─── which_in_path（不 panic） ─────────────────────────────────────────────

    #[test]
    fn which_in_path_returns_bool_for_dmesg() {
        let _ = which_in_path("dmesg");
    }

    #[test]
    fn which_in_path_returns_false_for_nonexistent() {
        assert!(!which_in_path("definitely-not-real-binary-xyz"));
    }

    #[test]
    fn validate_https_url_rules() {
        assert!(validate_https_url("https://example.com/a.ko"));
        assert!(validate_https_url("http://127.0.0.1:8080/x.ko"));
        assert!(!validate_https_url("ftp://x/y"));
        assert!(!validate_https_url("https://evil.com/x y.ko"));
    }
}
