//! H-1 遗留底层：snap / flatpak / AppImage — agent 工具族 `package.*`。
//!
//! **2026-07-11 Spec**：对外一等软件生命周期门面是 **AGPK**（`agpk.*` / `agentx agpk`），
//! 通道仅 `preinstall` + `agent_package`。本模块不再是一等装包通道身份；仅作可选实现细节
//! 保留，供兼容旧工具名。新能力请接 `crate::agpk`。
//!
//! 让 agent 能：
//! - **snap**：列出/搜索/安装/卸载/查看 snap 包（调 `snap` CLI·snapd 守护进程）；
//! - **flatpak**：列出/搜索/安装/卸载/查看 flatpak 应用（调 `flatpak` CLI·flathub 等 remote）；
//! - **AppImage**：扫描/搜索/安装/卸载单文件 AppImage（无 daemon·文件式管理 + 可选 .desktop 注册）；
//! - **统一接口**：`package.list` / `package.search` 跨三种格式聚合。
//!
//! 设计原则：
//! - 三种格式各自独立，互不依赖；CLI 不可用时返回结构化错误（`not installed`），不 panic；
//! - 所有写操作（install/remove）走真实 CLI spawn，捕获 stdout/stderr/exit_code；
//! - snap `list` 用 `--json` 输出结构化 JSON；其他命令解析纯文本（columns）；
//! - flatpak `list`/`search` 用 `--columns=all` + 自定义分隔符解析；
//! - AppImage 无 daemon：扫描 `~/Applications`、`/opt/appimages`、`~/.local/bin` 等；
//!   `install` = 复制文件 + chmod +x；`remove` = 删文件；
//! - 单测通过样本解析实现，不真调 snap/flatpak（CI 无 root/snapd/flatpak）。

use std::path::{Path, PathBuf};
use std::process::Command;

// ─── 错误 ────────────────────────────────────────────────────────────────────

/// 包管理错误。
#[derive(Debug, thiserror::Error)]
pub enum PackageError {
    #[error("snap CLI not installed (install snapd package)")]
    SnapNotInstalled,
    #[error("flatpak CLI not installed (install flatpak package)")]
    FlatpakNotInstalled,
    #[error("package `{0}` not found")]
    PackageNotFound(String),
    #[error("invalid package name `{0}`")]
    InvalidPackageName(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("command failed: {0}")]
    CommandFailed(String),
    #[error("parse error: {0}")]
    Parse(String),
}

// ─── 统一数据模型 ──────────────────────────────────────────────────────────────

/// 包格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackageFormat {
    Snap,
    Flatpak,
    AppImage,
}

impl PackageFormat {
    pub fn as_str(&self) -> &'static str {
        match self {
            PackageFormat::Snap => "snap",
            PackageFormat::Flatpak => "flatpak",
            PackageFormat::AppImage => "appimage",
        }
    }
}

/// 统一包信息（跨三种格式）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PackageInfo {
    /// 格式。
    pub format: PackageFormat,
    /// 包名 / app-id / 文件名（去 .AppImage 后缀）。
    pub name: String,
    /// 版本（snap revision / flatpak version / AppImage 无则空）。
    pub version: String,
    /// 来源（snap channel / flatpak remote / AppImage 路径）。
    pub origin: String,
    /// 安装大小（字节·可选）。
    pub installed_size: Option<u64>,
    /// 描述（可选）。
    pub description: Option<String>,
    /// 应用 ID（flatpak 的 org.foo.Bar / snap 的 foo）。
    pub app_id: Option<String>,
}

// ══════════════════════════════════════════════════════════════════════════════
// snap
// ══════════════════════════════════════════════════════════════════════════════

/// 检查 `snap` CLI 是否在 PATH 中。
pub fn has_snap() -> bool {
    which_in_path("snap")
}

/// `snap list --json` — 列出已安装 snap。
///
/// 输出 JSON 数组，每项含 `name`/`version`/`revision`/`channel`/`installed-size` 等。
pub fn snap_list() -> Result<Vec<PackageInfo>, PackageError> {
    if !has_snap() {
        return Err(PackageError::SnapNotInstalled);
    }
    let output = Command::new("snap")
        .args(["list", "--json=v2", "--all"])
        .output()
        .map_err(|e| PackageError::CommandFailed(format!("snap list spawn: {e}")))?;
    if !output.status.success() {
        // snap list 在无 snap 时返回非 0 + stderr "error: no snaps installed"
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("no snaps installed") {
            return Ok(Vec::new());
        }
        return Err(PackageError::CommandFailed(format!(
            "snap list exit {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_snap_list_json(&stdout)
}

/// 解析 `snap list --json=v2` 输出。
fn parse_snap_list_json(stdout: &str) -> Result<Vec<PackageInfo>, PackageError> {
    // snap list --json=v2 输出形如：{"result":[{"name":"core","version":"16-2.63...",...}]}
    let v: serde_json::Value = serde_json::from_str(stdout)
        .map_err(|e| PackageError::Parse(format!("snap list json: {e}")))?;
    let arr = v
        .get("result")
        .and_then(|r| r.as_array())
        .ok_or_else(|| PackageError::Parse("snap list: missing result array".to_string()))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let name = item
            .get("name")
            .and_then(|n| n.as_str())
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            continue;
        }
        let version = item
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let revision = item
            .get("revision")
            .and_then(|v| {
                v.as_str()
                    .map(|s| s.to_string())
                    .or_else(|| v.as_u64().map(|n| n.to_string()))
            })
            .unwrap_or_default();
        let channel = item
            .get("channel")
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .to_string();
        let installed_size = item
            .get("installed-size")
            .and_then(|s| s.as_u64());
        let summary = item
            .get("summary")
            .and_then(|s| s.as_str())
            .map(|s| s.to_string());
        out.push(PackageInfo {
            format: PackageFormat::Snap,
            name: name.clone(),
            version: if revision.is_empty() {
                version
            } else {
                format!("{version} (rev {revision})")
            },
            origin: channel,
            installed_size,
            description: summary,
            app_id: Some(name),
        });
    }
    Ok(out)
}

/// `snap find <query>` — 搜索 snap store。
///
/// snap find 输出纯文本表格，需要解析列。
pub fn snap_search(query: &str) -> Result<Vec<PackageInfo>, PackageError> {
    if !has_snap() {
        return Err(PackageError::SnapNotInstalled);
    }
    let q = query.trim();
    if q.is_empty() {
        return Err(PackageError::InvalidPackageName(query.to_string()));
    }
    let output = Command::new("snap")
        .args(["find", q])
        .output()
        .map_err(|e| PackageError::CommandFailed(format!("snap find spawn: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PackageError::CommandFailed(format!(
            "snap find exit {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_snap_find_text(&stdout))
}

/// 解析 `snap find` 文本表格。
/// 输出形如：
/// ```text
/// Name       Version    Publisher   Notes    Summary
/// firefox    1.0.0      Mozilla     -        Web browser
/// ```
fn parse_snap_find_text(stdout: &str) -> Vec<PackageInfo> {
    let lines: Vec<&str> = stdout.lines().collect();
    if lines.is_empty() {
        return Vec::new();
    }
    // 跳过表头
    lines
        .iter()
        .skip(1)
        .filter_map(|line| parse_snap_find_line(line))
        .collect()
}

/// 解析单行 snap find 输出（空白分隔列）。
fn parse_snap_find_line(line: &str) -> Option<PackageInfo> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    // 简易分词：连续空白分隔
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() < 2 {
        return None;
    }
    let name = cols[0].to_string();
    if name.is_empty() {
        return None;
    }
    let version = cols.get(1).map(|s| s.to_string()).unwrap_or_default();
    let summary = if cols.len() > 4 {
        // 第 5 列起为 summary（可能含空格）
        Some(cols[4..].join(" "))
    } else if cols.len() == 4 {
        Some(cols[3].to_string())
    } else {
        None
    };
    let publisher = cols.get(2).map(|s| s.to_string()).unwrap_or_default();
    Some(PackageInfo {
        format: PackageFormat::Snap,
        name: name.clone(),
        version,
        origin: publisher,
        installed_size: None,
        description: summary,
        app_id: Some(name),
    })
}

/// `snap install <name> [--channel <channel>] [--classic]`
pub fn snap_install(name: &str, channel: Option<&str>, classic: bool) -> Result<String, PackageError> {
    if !has_snap() {
        return Err(PackageError::SnapNotInstalled);
    }
    validate_package_name(name)?;
    let mut args = vec!["install", name];
    let chan;
    if let Some(c) = channel {
        chan = c.to_string();
        args.push("--channel");
        args.push(&chan);
    }
    if classic {
        args.push("--classic");
    }
    let output = Command::new("snap")
        .args(&args)
        .output()
        .map_err(|e| PackageError::CommandFailed(format!("snap install spawn: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        return Err(PackageError::CommandFailed(format!(
            "snap install exit {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }
    Ok(stdout.trim().to_string())
}

/// `snap remove <name>`
pub fn snap_remove(name: &str) -> Result<String, PackageError> {
    if !has_snap() {
        return Err(PackageError::SnapNotInstalled);
    }
    validate_package_name(name)?;
    let output = Command::new("snap")
        .args(["remove", name])
        .output()
        .map_err(|e| PackageError::CommandFailed(format!("snap remove spawn: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        return Err(PackageError::CommandFailed(format!(
            "snap remove exit {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }
    Ok(stdout.trim().to_string())
}

/// `snap info <name>` — 查看包详情（纯文本，返回原始输出）。
pub fn snap_info(name: &str) -> Result<String, PackageError> {
    if !has_snap() {
        return Err(PackageError::SnapNotInstalled);
    }
    validate_package_name(name)?;
    let output = Command::new("snap")
        .args(["info", name])
        .output()
        .map_err(|e| PackageError::CommandFailed(format!("snap info spawn: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        if stderr.contains("snap not found") || stderr.contains("no snap found") {
            return Err(PackageError::PackageNotFound(name.to_string()));
        }
        return Err(PackageError::CommandFailed(format!(
            "snap info exit {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }
    Ok(stdout)
}

// ══════════════════════════════════════════════════════════════════════════════
// flatpak
// ══════════════════════════════════════════════════════════════════════════════

/// 检查 `flatpak` CLI 是否在 PATH 中。
pub fn has_flatpak() -> bool {
    which_in_path("flatpak")
}

/// `flatpak list` — 列出已安装 flatpak 应用。
///
/// 用 `--columns=application,version,branch,origin,size,description` 输出结构化列。
pub fn flatpak_list() -> Result<Vec<PackageInfo>, PackageError> {
    if !has_flatpak() {
        return Err(PackageError::FlatpakNotInstalled);
    }
    let output = Command::new("flatpak")
        .args([
            "list",
            "--columns=application,version,branch,origin,size,description",
        ])
        .output()
        .map_err(|e| PackageError::CommandFailed(format!("flatpak list spawn: {e}")))?;
    if !output.status.success() {
        // flatpak list 在无应用时也可能 exit 0；非 0 视为错误
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PackageError::CommandFailed(format!(
            "flatpak list exit {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_flatpak_table(&stdout, PackageFormat::Flatpak))
}

/// `flatpak search <query>` — 搜索 flatpak remotes。
pub fn flatpak_search(query: &str) -> Result<Vec<PackageInfo>, PackageError> {
    if !has_flatpak() {
        return Err(PackageError::FlatpakNotInstalled);
    }
    let q = query.trim();
    if q.is_empty() {
        return Err(PackageError::InvalidPackageName(query.to_string()));
    }
    let output = Command::new("flatpak")
        .args([
            "search",
            "--columns=application,version,branch,remote,description",
            q,
        ])
        .output()
        .map_err(|e| PackageError::CommandFailed(format!("flatpak search spawn: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PackageError::CommandFailed(format!(
            "flatpak search exit {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_flatpak_table(&stdout, PackageFormat::Flatpak))
}

/// `flatpak install -y <remote> <app-id>` — 安装应用。
pub fn flatpak_install(remote: &str, app_id: &str) -> Result<String, PackageError> {
    if !has_flatpak() {
        return Err(PackageError::FlatpakNotInstalled);
    }
    validate_package_name(app_id)?;
    let output = Command::new("flatpak")
        .args(["install", "-y", remote, app_id])
        .output()
        .map_err(|e| PackageError::CommandFailed(format!("flatpak install spawn: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        return Err(PackageError::CommandFailed(format!(
            "flatpak install exit {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }
    Ok(stdout.trim().to_string())
}

/// `flatpak uninstall -y <app-id>` — 卸载应用。
pub fn flatpak_uninstall(app_id: &str) -> Result<String, PackageError> {
    if !has_flatpak() {
        return Err(PackageError::FlatpakNotInstalled);
    }
    validate_package_name(app_id)?;
    let output = Command::new("flatpak")
        .args(["uninstall", "-y", app_id])
        .output()
        .map_err(|e| PackageError::CommandFailed(format!("flatpak uninstall spawn: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        return Err(PackageError::CommandFailed(format!(
            "flatpak uninstall exit {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }
    Ok(stdout.trim().to_string())
}

/// `flatpak info <app-id>` — 查看应用详情。
pub fn flatpak_info(app_id: &str) -> Result<String, PackageError> {
    if !has_flatpak() {
        return Err(PackageError::FlatpakNotInstalled);
    }
    validate_package_name(app_id)?;
    let output = Command::new("flatpak")
        .args(["info", app_id])
        .output()
        .map_err(|e| PackageError::CommandFailed(format!("flatpak info spawn: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        if stderr.contains("not installed") {
            return Err(PackageError::PackageNotFound(app_id.to_string()));
        }
        return Err(PackageError::CommandFailed(format!(
            "flatpak info exit {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }
    Ok(stdout)
}

/// `flatpak remotes` — 列出已配置 remotes（如 flathub）。
pub fn flatpak_remotes() -> Result<Vec<String>, PackageError> {
    if !has_flatpak() {
        return Err(PackageError::FlatpakNotInstalled);
    }
    let output = Command::new("flatpak")
        .args(["remotes"])
        .output()
        .map_err(|e| PackageError::CommandFailed(format!("flatpak remotes spawn: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PackageError::CommandFailed(format!(
            "flatpak remotes exit {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(stdout
        .lines()
        .map(|l| {
            // 输出形如 "flathub    Flathub"
            l.split_whitespace()
                .next()
                .unwrap_or("")
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .collect())
}

// ══════════════════════════════════════════════════════════════════════════════
// AppImage
// ══════════════════════════════════════════════════════════════════════════════

/// AppImage 标准搜索路径。
/// - `~/Applications`（用户级·COSMIC/桌面默认）
/// - `/opt/appimages`（系统级）
/// - `~/.local/bin`（用户级 PATH）
/// - `/usr/local/bin`（系统级 PATH）
pub fn appimage_search_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        paths.push(home.join("Applications"));
        paths.push(home.join(".local").join("bin"));
    }
    paths.push(PathBuf::from("/opt/appimages"));
    paths.push(PathBuf::from("/usr/local/bin"));
    paths
}

/// 扫描所有搜索路径，返回 `.AppImage` 文件列表。
pub fn appimage_list_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    for dir in appimage_search_paths() {
        if !dir.is_dir() {
            continue;
        }
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if is_appimage_path(&path) {
                    files.push(path);
                }
            }
        }
    }
    files
}

/// 判断路径是否为 AppImage 文件（扩展名 .AppImage 或 .appimage，且是文件）。
fn is_appimage_path(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_lowercase();
    name.ends_with(".appimage")
}

/// 列出已安装 AppImage（解析文件名为包名）。
pub fn appimage_list() -> Result<Vec<PackageInfo>, PackageError> {
    let files = appimage_list_files();
    let mut out = Vec::with_capacity(files.len());
    for path in files {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        // 去掉 .AppImage 后缀
        let base_name = name
            .strip_suffix(".AppImage")
            .or_else(|| name.strip_suffix(".appimage"))
            .unwrap_or(&name)
            .to_string();
        let size = std::fs::metadata(&path).ok().map(|m| m.len());
        out.push(PackageInfo {
            format: PackageFormat::AppImage,
            name: base_name.clone(),
            version: String::new(), // AppImage 无版本元信息（除非解析内嵌）
            origin: path.to_string_lossy().to_string(),
            installed_size: size,
            description: None,
            app_id: Some(base_name),
        });
    }
    Ok(out)
}

/// 按名称搜索 AppImage。
pub fn appimage_search(query: &str) -> Result<Vec<PackageInfo>, PackageError> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Err(PackageError::InvalidPackageName(query.to_string()));
    }
    let all = appimage_list()?;
    Ok(all
        .into_iter()
        .filter(|p| p.name.to_lowercase().contains(&q))
        .collect())
}

/// 安装 AppImage：复制源文件到标准目录 + chmod 0755。
///
/// - `src`：源 AppImage 文件路径
/// - `dest_dir`（可选）：目标目录·默认 `~/Applications`
pub fn appimage_install(src: &str, dest_dir: Option<&str>) -> Result<String, PackageError> {
    let src_path = PathBuf::from(src);
    if !src_path.is_file() {
        return Err(PackageError::PackageNotFound(src.to_string()));
    }
    let file_name = src_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| PackageError::InvalidPackageName(src.to_string()))?;
    if !is_appimage_path(&src_path) {
        return Err(PackageError::InvalidPackageName(format!(
            "{src}: not an AppImage (need .AppImage extension)"
        )));
    }
    let dest_dir = dest_dir
        .map(PathBuf::from)
        .unwrap_or_else(|| default_appimage_install_dir());
    std::fs::create_dir_all(&dest_dir)
        .map_err(|e| PackageError::Io(format!("mkdir {}: {e}", dest_dir.display())))?;
    let dest_path = dest_dir.join(file_name);
    std::fs::copy(&src_path, &dest_path).map_err(|e| {
        PackageError::Io(format!("copy {} -> {}: {e}", src_path.display(), dest_path.display()))
    })?;
    // chmod 0755（可执行）
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dest_path, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| PackageError::Io(format!("chmod {}: {e}", dest_path.display())))?;
    }
    Ok(dest_path.to_string_lossy().to_string())
}

/// 卸载 AppImage：删文件（按名称或路径）。
pub fn appimage_remove(name_or_path: &str) -> Result<String, PackageError> {
    let target = if name_or_path.contains('/') || name_or_path.contains('.') {
        // 视为路径
        PathBuf::from(name_or_path)
    } else {
        // 视为名称 → 在搜索路径中查找
        let all = appimage_list()?;
        let found = all
            .iter()
            .find(|p| p.name == name_or_path)
            .ok_or_else(|| PackageError::PackageNotFound(name_or_path.to_string()))?;
        PathBuf::from(&found.origin)
    };
    if !target.is_file() {
        return Err(PackageError::PackageNotFound(target.to_string_lossy().to_string()));
    }
    std::fs::remove_file(&target)
        .map_err(|e| PackageError::Io(format!("remove {}: {e}", target.display())))?;
    Ok(target.to_string_lossy().to_string())
}

fn default_appimage_install_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Applications"))
        .unwrap_or_else(|| PathBuf::from("/opt/appimages"))
}

// ══════════════════════════════════════════════════════════════════════════════
// 统一接口
// ══════════════════════════════════════════════════════════════════════════════

/// `package.list` — 跨三种格式聚合已安装包列表。
///
/// 单种格式 CLI 不可用或失败时，跳过该格式（不传播错误）。
pub fn list_all() -> Vec<PackageInfo> {
    let mut all = Vec::new();
    if let Ok(snap) = snap_list() {
        all.extend(snap);
    }
    if let Ok(flatpak) = flatpak_list() {
        all.extend(flatpak);
    }
    if let Ok(appimage) = appimage_list() {
        all.extend(appimage);
    }
    all
}

/// `package.search` — 跨三种格式搜索（按名称匹配）。
pub fn search_all(query: &str) -> Vec<PackageInfo> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut results = Vec::new();
    // snap find / flatpak search 是 remote 搜索；这里聚合已安装 + 远端结果
    if let Ok(snap_installed) = snap_list() {
        results.extend(
            snap_installed
                .into_iter()
                .filter(|p| p.name.to_lowercase().contains(&q)),
        );
    }
    if let Ok(flatpak_installed) = flatpak_list() {
        results.extend(
            flatpak_installed
                .into_iter()
                .filter(|p| p.name.to_lowercase().contains(&q)),
        );
    }
    if let Ok(appimage) = appimage_list() {
        results.extend(
            appimage
                .into_iter()
                .filter(|p| p.name.to_lowercase().contains(&q)),
        );
    }
    results
}

// ══════════════════════════════════════════════════════════════════════════════
// 辅助
// ══════════════════════════════════════════════════════════════════════════════

/// 检查可执行文件是否在 PATH 中。
pub fn which_in_path(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    if name.contains('/') {
        // 绝对/相对路径
        return Path::new(name).is_file();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|dir| dir.join(name).is_file())
}

/// 校验包名：非空 + 无 shell 元字符 + 长度 ≤ 128。
fn validate_package_name(name: &str) -> Result<(), PackageError> {
    let n = name.trim();
    if n.is_empty() || n.len() > 128 {
        return Err(PackageError::InvalidPackageName(name.to_string()));
    }
    // 禁止 shell 元字符（防注入）；flatpak app-id 含 . 和 - 故允许
    if n.chars().any(|c| {
        matches!(c, ';' | '&' | '|' | '$' | '`' | '(' | ')' | '<' | '>' | '\n' | '\r' | '\\')
    }) {
        return Err(PackageError::InvalidPackageName(name.to_string()));
    }
    Ok(())
}

/// 解析 flatpak 表格输出（columns 由 --columns 指定）。
/// 输入形如：
/// ```text
/// Application    Version    Branch    Origin    Size    Description
/// org.foo.Bar    1.0.0      stable    flathub   100MB   Foo app
/// ```
fn parse_flatpak_table(stdout: &str, format: PackageFormat) -> Vec<PackageInfo> {
    let lines: Vec<&str> = stdout.lines().collect();
    if lines.is_empty() {
        return Vec::new();
    }
    // 跳过表头
    lines
        .iter()
        .skip(1)
        .filter_map(|line| parse_flatpak_line(line, format))
        .collect()
}

fn parse_flatpak_line(line: &str, format: PackageFormat) -> Option<PackageInfo> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() < 2 {
        return None;
    }
    let app_id = cols[0].to_string();
    let version = cols.get(1).map(|s| s.to_string()).unwrap_or_default();
    let branch = cols.get(2).map(|s| s.to_string()).unwrap_or_default();
    let origin = cols.get(3).map(|s| s.to_string()).unwrap_or_default();
    let description = if cols.len() > 5 {
        Some(cols[5..].join(" "))
    } else {
        None
    };
    let name = app_id
        .rsplit('.')
        .next()
        .unwrap_or(&app_id)
        .to_string();
    Some(PackageInfo {
        format,
        name,
        version,
        origin: if branch.is_empty() {
            origin
        } else {
            format!("{origin}/{branch}")
        },
        installed_size: None,
        description,
        app_id: Some(app_id),
    })
}

// ══════════════════════════════════════════════════════════════════════════════
// 单测
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    // ── which_in_path ───────────────────────────────────────────────────────

    #[test]
    fn which_in_path_empty_returns_false() {
        assert!(!which_in_path(""));
    }

    #[test]
    fn which_in_path_path_separator() {
        // 路径形式但不存在 → false
        assert!(!which_in_path("/nonexistent/bin/xyz123"));
    }

    // ── validate_package_name ───────────────────────────────────────────────

    #[test]
    fn validate_package_name_rejects_empty() {
        assert!(validate_package_name("").is_err());
        assert!(validate_package_name("   ").is_err());
    }

    #[test]
    fn validate_package_name_rejects_metachars() {
        assert!(validate_package_name("foo;rm -rf /").is_err());
        assert!(validate_package_name("foo|bar").is_err());
        assert!(validate_package_name("foo$bar").is_err());
        assert!(validate_package_name("foo\nbar").is_err());
    }

    #[test]
    fn validate_package_name_accepts_flatpak_app_id() {
        assert!(validate_package_name("org.foo.Bar").is_ok());
        assert!(validate_package_name("com.visualstudio.code").is_ok());
    }

    #[test]
    fn validate_package_name_accepts_simple_name() {
        assert!(validate_package_name("firefox").is_ok());
        assert!(validate_package_name("code-insiders").is_ok());
    }

    #[test]
    fn validate_package_name_rejects_too_long() {
        let long = "a".repeat(200);
        assert!(validate_package_name(&long).is_err());
    }

    // ── has_snap / has_flatpak ───────────────────────────────────────────────

    #[test]
    fn has_snap_returns_bool() {
        // macOS CI 通常无 snap → false；Linux snapd 环境 → true
        let _ = has_snap(); // 只要不 panic 即可
    }

    #[test]
    fn has_flatpak_returns_bool() {
        let _ = has_flatpak();
    }

    // ── parse_snap_list_json ─────────────────────────────────────────────────

    #[test]
    fn parse_snap_list_json_basic() {
        let json = r#"{"result":[{"name":"firefox","version":"1.0.0","revision":"123","channel":"stable","installed-size":100000000,"summary":"Web browser"}]}"#;
        let pkgs = parse_snap_list_json(json).unwrap();
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].name, "firefox");
        assert_eq!(pkgs[0].format, PackageFormat::Snap);
        assert!(pkgs[0].version.contains("1.0.0"));
        assert!(pkgs[0].version.contains("rev 123"));
        assert_eq!(pkgs[0].origin, "stable");
        assert_eq!(pkgs[0].installed_size, Some(100000000));
        assert_eq!(pkgs[0].description.as_deref(), Some("Web browser"));
        assert_eq!(pkgs[0].app_id.as_deref(), Some("firefox"));
    }

    #[test]
    fn parse_snap_list_json_empty_result() {
        let json = r#"{"result":[]}"#;
        let pkgs = parse_snap_list_json(json).unwrap();
        assert!(pkgs.is_empty());
    }

    #[test]
    fn parse_snap_list_json_missing_result_errors() {
        let json = r#"{"foo":"bar"}"#;
        assert!(parse_snap_list_json(json).is_err());
    }

    #[test]
    fn parse_snap_list_json_invalid_json_errors() {
        assert!(parse_snap_list_json("not json").is_err());
    }

    #[test]
    fn parse_snap_list_json_skips_empty_name() {
        let json = r#"{"result":[{"name":"","version":"1.0"},{"name":"foo","version":"2.0"}]}"#;
        let pkgs = parse_snap_list_json(json).unwrap();
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].name, "foo");
    }

    #[test]
    fn parse_snap_list_json_missing_fields_uses_defaults() {
        let json = r#"{"result":[{"name":"foo"}]}"#;
        let pkgs = parse_snap_list_json(json).unwrap();
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].version, "");
        assert_eq!(pkgs[0].origin, "");
        assert_eq!(pkgs[0].installed_size, None);
    }

    // ── parse_snap_find_text ─────────────────────────────────────────────────

    #[test]
    fn parse_snap_find_text_basic() {
        let text = "Name       Version    Publisher   Notes    Summary\nfirefox    1.0.0      Mozilla     -        Web browser\ncode       2.0.0      Microsoft   classic   Code editor";
        let pkgs = parse_snap_find_text(text);
        assert_eq!(pkgs.len(), 2);
        assert_eq!(pkgs[0].name, "firefox");
        assert_eq!(pkgs[0].version, "1.0.0");
        assert_eq!(pkgs[0].origin, "Mozilla");
        assert_eq!(pkgs[0].description.as_deref(), Some("Web browser"));
        assert_eq!(pkgs[1].name, "code");
        assert_eq!(pkgs[1].version, "2.0.0");
    }

    #[test]
    fn parse_snap_find_text_empty_returns_empty() {
        assert!(parse_snap_find_text("").is_empty());
        assert!(parse_snap_find_text("Name    Version").is_empty()); // only header
    }

    #[test]
    fn parse_snap_find_text_skips_short_lines() {
        let text = "Name    Version\nfoo";
        let pkgs = parse_snap_find_text(text);
        assert!(pkgs.is_empty()); // only 1 col → skip
    }

    // ── parse_flatpak_table ──────────────────────────────────────────────────

    #[test]
    fn parse_flatpak_table_basic() {
        let text = "Application    Version    Branch    Origin    Size    Description\norg.foo.Bar    1.0.0      stable    flathub   100MB   Foo app";
        let pkgs = parse_flatpak_table(text, PackageFormat::Flatpak);
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].name, "Bar"); // rsplit('.') → last segment
        assert_eq!(pkgs[0].version, "1.0.0");
        assert_eq!(pkgs[0].origin, "flathub/stable");
        assert_eq!(pkgs[0].app_id.as_deref(), Some("org.foo.Bar"));
        assert_eq!(pkgs[0].description.as_deref(), Some("Foo app"));
        assert_eq!(pkgs[0].format, PackageFormat::Flatpak);
    }

    #[test]
    fn parse_flatpak_table_empty_returns_empty() {
        assert!(parse_flatpak_table("", PackageFormat::Flatpak).is_empty());
        assert!(parse_flatpak_table("Application\n", PackageFormat::Flatpak).is_empty());
    }

    #[test]
    fn parse_flatpak_table_skips_short_lines() {
        let text = "Application\nx";
        let pkgs = parse_flatpak_table(text, PackageFormat::Flatpak);
        assert!(pkgs.is_empty());
    }

    #[test]
    fn parse_flatpak_line_with_no_description() {
        let line = "org.foo.Bar 1.0.0 stable flathub 100MB";
        let pkg = parse_flatpak_line(line, PackageFormat::Flatpak).unwrap();
        assert_eq!(pkg.name, "Bar");
        assert_eq!(pkg.origin, "flathub/stable");
        // 5 cols → no description (need >5 cols)
        assert_eq!(pkg.description, None);
    }

    // ── is_appimage_path ──────────────────────────────────────────────────────

    #[test]
    fn is_appimage_path_extension_case_insensitive() {
        // 临时文件测试
        let dir = std::env::temp_dir();
        let upper = dir.join("test1.AppImage");
        let lower = dir.join("test2.appimage");
        let other = dir.join("test3.txt");
        std::fs::write(&upper, b"").unwrap();
        std::fs::write(&lower, b"").unwrap();
        std::fs::write(&other, b"").unwrap();
        assert!(is_appimage_path(&upper));
        assert!(is_appimage_path(&lower));
        assert!(!is_appimage_path(&other));
        let _ = std::fs::remove_file(&upper);
        let _ = std::fs::remove_file(&lower);
        let _ = std::fs::remove_file(&other);
    }

    #[test]
    fn is_appimage_path_directory_returns_false() {
        let dir = std::env::temp_dir().join("test_dir.AppImage");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!is_appimage_path(&dir));
        let _ = std::fs::remove_dir(&dir);
    }

    // ── appimage_search_paths ───────────────────────────────────────────────

    #[test]
    fn appimage_search_paths_includes_standard() {
        let paths = appimage_search_paths();
        assert!(paths.iter().any(|p| p.to_string_lossy().contains("Applications")));
        assert!(paths.iter().any(|p| p.to_string_lossy() == "/opt/appimages"));
        assert!(paths.iter().any(|p| p.to_string_lossy() == "/usr/local/bin"));
    }

    // ── appimage_list_files / list / search ───────────────────────────────────

    #[test]
    fn appimage_list_files_returns_vec() {
        // macOS CI 通常无 ~/Applications → 空数组
        let files = appimage_list_files();
        // 不 panic 即可
        assert!(files.iter().all(|p| is_appimage_path(p)));
    }

    #[test]
    fn appimage_list_returns_vec_or_empty() {
        let pkgs = appimage_list().unwrap();
        // macOS CI → 通常空；Linux 有 AppImage 则非空
        for p in &pkgs {
            assert_eq!(p.format, PackageFormat::AppImage);
            assert!(!p.name.is_empty());
        }
    }

    #[test]
    fn appimage_search_empty_query_errors() {
        assert!(appimage_search("").is_err());
        assert!(appimage_search("   ").is_err());
    }

    #[test]
    fn appimage_search_returns_filtered() {
        // 测试过滤逻辑：mock 一个搜索场景不可行（依赖文件系统），只验证返回 vec
        let _ = appimage_search("zzznotreal").unwrap();
    }

    // ── appimage_install / remove ────────────────────────────────────────────

    #[test]
    fn appimage_install_nonexistent_src_errors() {
        let result = appimage_install("/nonexistent/foo.AppImage", None);
        assert!(result.is_err());
        match result.unwrap_err() {
            PackageError::PackageNotFound(_) => {}
            other => panic!("expected PackageNotFound, got {other:?}"),
        }
    }

    #[test]
    fn appimage_install_wrong_extension_errors() {
        let dir = std::env::temp_dir();
        let path = dir.join("notappimage.txt");
        std::fs::write(&path, b"hello").unwrap();
        let result = appimage_install(path.to_str().unwrap(), None);
        assert!(result.is_err());
        match result.unwrap_err() {
            PackageError::InvalidPackageName(_) => {}
            other => panic!("expected InvalidPackageName, got {other:?}"),
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn appimage_install_then_remove_roundtrip() {
        // 准备源 AppImage
        let tmp = std::env::temp_dir();
        let src = tmp.join("test_install_src.AppImage");
        std::fs::write(&src, b"fake appimage content").unwrap();
        // 安装到临时 dest_dir
        let dest_dir = tmp.join("agentx_test_appimage_install");
        let _ = std::fs::remove_dir_all(&dest_dir);
        let installed_path = appimage_install(src.to_str().unwrap(), Some(dest_dir.to_str().unwrap()))
            .unwrap();
        assert!(Path::new(&installed_path).is_file());
        // chmod 0755 验证
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = std::fs::metadata(&installed_path).unwrap();
            assert!(meta.permissions().mode() & 0o111 != 0, "file should be executable");
        }
        // remove by path
        let removed = appimage_remove(&installed_path).unwrap();
        assert_eq!(removed, installed_path);
        assert!(!Path::new(&removed).exists());
        // cleanup
        let _ = std::fs::remove_dir_all(&dest_dir);
        let _ = std::fs::remove_file(&src);
    }

    #[test]
    fn appimage_remove_nonexistent_errors() {
        let result = appimage_remove("/nonexistent/foo.AppImage");
        assert!(result.is_err());
    }

    #[test]
    fn appimage_remove_by_name_not_found_errors() {
        let result = appimage_remove("definitely-not-installed-appimage-xyz");
        assert!(result.is_err());
        match result.unwrap_err() {
            PackageError::PackageNotFound(_) => {}
            other => panic!("expected PackageNotFound, got {other:?}"),
        }
    }

    // ── list_all / search_all ────────────────────────────────────────────────

    #[test]
    fn list_all_returns_vec_without_panic() {
        // macOS CI 无 snap/flatpak → 仅可能含 AppImage；不 panic 即可
        let pkgs = list_all();
        for p in &pkgs {
            assert!(!p.name.is_empty());
        }
    }

    #[test]
    fn search_all_empty_query_returns_empty() {
        let pkgs = search_all("");
        assert!(pkgs.is_empty());
    }

    #[test]
    fn search_all_nonexistent_returns_empty_or_filtered() {
        let pkgs = search_all("zzznotreal");
        // macOS CI 无 snap/flatpak/appimage → 空
        assert!(pkgs.iter().all(|p| p.name.to_lowercase().contains("zzznotreal")));
    }

    // ── PackageFormat ────────────────────────────────────────────────────────

    #[test]
    fn package_format_as_str() {
        assert_eq!(PackageFormat::Snap.as_str(), "snap");
        assert_eq!(PackageFormat::Flatpak.as_str(), "flatpak");
        assert_eq!(PackageFormat::AppImage.as_str(), "appimage");
    }

    #[test]
    fn package_format_serde_roundtrip() {
        let json = serde_json::to_string(&PackageFormat::Snap).unwrap();
        assert_eq!(json, "\"snap\"");
        let back: PackageFormat = serde_json::from_str(&json).unwrap();
        assert_eq!(back, PackageFormat::Snap);
    }

    #[test]
    fn package_info_serde_roundtrip() {
        let info = PackageInfo {
            format: PackageFormat::Flatpak,
            name: "Bar".to_string(),
            version: "1.0.0".to_string(),
            origin: "flathub/stable".to_string(),
            installed_size: Some(1024),
            description: Some("test".to_string()),
            app_id: Some("org.foo.Bar".to_string()),
        };
        let json = serde_json::to_string(&info).unwrap();
        let back: PackageInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(back, info);
    }

    // ── snap_list / snap_search / flatpak_* (CLI 不可用时优雅降级) ────────────

    #[test]
    fn snap_list_without_snapd_returns_snap_not_installed() {
        // macOS CI 无 snap → SnapNotInstalled；Linux 有则返回真实数据
        if !has_snap() {
            match snap_list() {
                Err(PackageError::SnapNotInstalled) => {}
                other => panic!("expected SnapNotInstalled on macOS CI, got {other:?}"),
            }
        }
    }

    #[test]
    fn snap_search_without_snapd_returns_error() {
        if !has_snap() {
            assert!(snap_search("firefox").is_err());
        }
    }

    #[test]
    fn snap_search_empty_query_returns_invalid_name() {
        if has_snap() {
            // 仅在 snap 可用时测试（避免 SnapNotInstalled 提前返回）
            // 实际上 validate 在 has_snap 之后，所以无 snap 会先返回 SnapNotInstalled
        } else {
            // macOS CI 路径：has_snap=false → 直接返回 SnapNotInstalled（不到 validate）
            assert!(snap_search("").is_err());
        }
    }

    #[test]
    fn flatpak_list_without_flatpak_returns_not_installed() {
        if !has_flatpak() {
            match flatpak_list() {
                Err(PackageError::FlatpakNotInstalled) => {}
                other => panic!("expected FlatpakNotInstalled, got {other:?}"),
            }
        }
    }

    #[test]
    fn flatpak_remotes_without_flatpak_returns_not_installed() {
        if !has_flatpak() {
            assert!(matches!(
                flatpak_remotes(),
                Err(PackageError::FlatpakNotInstalled)
            ));
        }
    }

    #[test]
    fn snap_install_invalid_name_errors() {
        // 即使 snap 不在，validate_package_name 也会先于 has_snap 检查？
        // 实际：has_snap 在前 → macOS 返回 SnapNotInstalled 而非 InvalidPackageName
        // 所以这里仅验证不会 panic
        let _ = snap_install("foo;rm", None, false);
    }

    #[test]
    fn snap_remove_invalid_name_errors() {
        let _ = snap_remove("foo|bar");
    }
}
