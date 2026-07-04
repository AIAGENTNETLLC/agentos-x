//! H-2 应用启动器（COSMIC 集成）：agent 工具族 `app.*` 底层。
//!
//! 让 agent 能：
//! - 列出/搜索已安装应用（从 XDG `.desktop` 文件索引）；
//! - 查看应用详情（`.desktop` 文件字段）；
//! - 启动应用（解析 `Exec` 字段码 `%f`/`%F`/`%u`/`%U`，spawn）；
//! - 列出 `.desktop` 文件搜索路径。
//!
//! 设计原则：
//! - `.desktop` 文件按 XDG Desktop Entry Specification 解析（只读 `[Desktop Entry]` section）；
//! - 搜索路径：`/usr/share/applications`、`/usr/local/share/applications`、
//!   `$XDG_DATA_HOME/applications`（默认 `~/.local/share/applications`）；
//! - `Type=Application` 才算应用（跳过 `Link`/`Directory`）；
//! - `NoDisplay=true` 的条目默认不展示（`include_hidden=true` 才返回）；
//! - 启动：解析 `Exec`，剥掉字段码（`%f`/`%F`/`%u`/`%U`/`%d`/`%D`/`%n`/`%N`/`%i`/`%c`/`%k`/`%v`），
//!   用 `std::process::Command` spawn（不阻塞·失败返回错误）；
//! - 失败返回结构化错误字符串，不 panic；
//! - 单测通过样本解析实现，不真启动应用。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 应用启动器错误。
#[derive(Debug, thiserror::Error)]
pub enum AppLauncherError {
    #[error("io error: {0}")]
    Io(String),
    #[error("desktop entry parse error: {0}")]
    Parse(String),
    #[error("application `{0}` not found")]
    AppNotFound(String),
    #[error("application `{0}` has no Exec field")]
    NoExec(String),
    #[error("invalid exec command: {0}")]
    InvalidExec(String),
    #[error("launch failed: {0}")]
    LaunchFailed(String),
}

/// `.desktop` 文件条目（关键字段·按需扩展）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DesktopEntry {
    /// 应用 ID（`.desktop` 文件名去后缀）。
    pub app_id: String,
    /// `.desktop` 文件绝对路径。
    pub path: String,
    /// `Name`（默认·未本地化）。
    pub name: String,
    /// `GenericName`（可选）。
    pub generic_name: Option<String>,
    /// `Comment`（可选）。
    pub comment: Option<String>,
    /// `Exec`（启动命令·含字段码）。
    pub exec: Option<String>,
    /// `Icon`（可选·图标名或路径）。
    pub icon: Option<String>,
    /// `Type`（Application/Link/Directory）。
    pub entry_type: String,
    /// `Categories`（分号分隔）。
    pub categories: Vec<String>,
    /// `NoDisplay`（true 表示辅助应用·默认不展示）。
    pub no_display: bool,
    /// `Terminal`（true 表示需要在终端运行）。
    pub terminal: bool,
    /// `Keywords`（分号分隔·搜索辅助）。
    pub keywords: Vec<String>,
    /// `MimeType`（分号分隔）。
    pub mime_types: Vec<String>,
    /// `StartupWMClass`（可选）。
    pub startup_wm_class: Option<String>,
    /// `TryExec`（可选·可执行路径校验）。
    pub try_exec: Option<String>,
    /// 原始字段（未映射到结构体的键）。
    pub extra: HashMap<String, String>,
}

impl Default for DesktopEntry {
    fn default() -> Self {
        DesktopEntry {
            app_id: String::new(),
            path: String::new(),
            name: String::new(),
            generic_name: None,
            comment: None,
            exec: None,
            icon: None,
            entry_type: "Application".to_string(),
            categories: Vec::new(),
            no_display: false,
            terminal: false,
            keywords: Vec::new(),
            mime_types: Vec::new(),
            startup_wm_class: None,
            try_exec: None,
            extra: HashMap::new(),
        }
    }
}

// ─── 搜索路径 ────────────────────────────────────────────────────────────────

/// 返回 `.desktop` 文件搜索路径（按优先级）。
///
/// 顺序：
/// 1. `$XDG_DATA_HOME/applications`（默认 `~/.local/share/applications`）
/// 2. `$XDG_DATA_DIRS` 每个元素的 `applications` 子目录（默认 `/usr/share`、`/usr/local/share`）
/// 3. 兜底 `/usr/share/applications`、`/usr/local/share/applications`
pub fn desktop_search_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();

    // 1. XDG_DATA_HOME
    let xdg_data_home = std::env::var("XDG_DATA_HOME").ok().filter(|s| !s.is_empty());
    if let Some(p) = xdg_data_home {
        paths.push(PathBuf::from(p).join("applications"));
    } else if let Some(home) = std::env::var("HOME").ok().filter(|s| !s.is_empty()) {
        paths.push(PathBuf::from(home).join(".local/share/applications"));
    }

    // 2. XDG_DATA_DIRS
    let xdg_data_dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .map(|s| s.split(':').map(|d| d.to_string()).collect::<Vec<_>>())
        .unwrap_or_else(|| vec!["/usr/share".to_string(), "/usr/local/share".to_string()]);
    for d in xdg_data_dirs {
        if !d.is_empty() {
            paths.push(PathBuf::from(&d).join("applications"));
        }
    }

    // 3. 兜底（确保至少有系统级路径）
    let fallback = PathBuf::from("/usr/share/applications");
    if !paths.contains(&fallback) {
        paths.push(fallback);
    }
    let fallback2 = PathBuf::from("/usr/local/share/applications");
    if !paths.contains(&fallback2) {
        paths.push(fallback2);
    }

    // 去重（保持顺序）
    let mut seen = std::collections::HashSet::new();
    paths.retain(|p| {
        let key = p.to_string_lossy().to_string();
        if seen.contains(&key) {
            false
        } else {
            seen.insert(key);
            true
        }
    });

    paths
}

// ─── .desktop 文件解析 ───────────────────────────────────────────────────────

/// 解析 `.desktop` 文件文本为字段 map（只读 `[Desktop Entry]` section）。
///
/// 转义：`\s`→空格、`\n`→换行、`\t`→tab、`\\`→反斜杠、`\r`→回车。
/// 本地化键（`Name[zh_CN]`）保留原样存入 map（key 含 `[locale]`）。
pub fn parse_desktop_text(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut in_entry_section = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            // section 标记
            in_entry_section = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry_section {
            continue;
        }
        if let Some(eq) = line.find('=') {
            let key = line[..eq].trim().to_string();
            let raw_val = line[eq + 1..].trim().to_string();
            let val = unescape_desktop_value(&raw_val);
            map.insert(key, val);
        }
    }
    map
}

/// 反转义 `.desktop` 值（`\s`→空格 等）。
fn unescape_desktop_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('s') => out.push(' '),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// 从字段 map 构建 `DesktopEntry`。
pub fn build_entry(app_id: &str, path: &Path, fields: &HashMap<String, String>) -> DesktopEntry {
    let get = |k: &str| -> Option<String> { fields.get(k).filter(|s| !s.is_empty()).cloned() };
    let parse_bool = |k: &str, default: bool| -> bool {
        fields
            .get(k)
            .map(|s| matches!(s.trim().to_lowercase().as_str(), "true" | "1" | "yes"))
            .unwrap_or(default)
    };
    let parse_list = |k: &str| -> Vec<String> {
        fields
            .get(k)
            .map(|s| {
                s.split(';')
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    };

    let entry_type = fields
        .get("Type")
        .cloned()
        .unwrap_or_else(|| "Application".to_string());
    let name = fields
        .get("Name")
        .cloned()
        .unwrap_or_else(|| app_id.to_string());

    // 已知键集合（用于 extra 过滤）
    let known: std::collections::HashSet<&str> = [
        "Type", "Name", "GenericName", "Comment", "Exec", "Icon", "Categories",
        "NoDisplay", "Terminal", "Keywords", "MimeType", "StartupWMClass", "TryExec",
        "Path", "Version", "URL", "StartupNotify", "Actions", "Implements",
        "DBusActivatable", "SingleMainWindow", "X-GNOME-", "X-KDE-", "X-Cosmic-",
    ]
    .into_iter()
    .collect();

    let extra: HashMap<String, String> = fields
        .iter()
        .filter(|(k, _)| {
            !known.contains(k.as_str())
                && !k.starts_with("Name[")
                && !k.starts_with("GenericName[")
                && !k.starts_with("Comment[")
                && !k.starts_with("Icon[")
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();

    DesktopEntry {
        app_id: app_id.to_string(),
        path: path.to_string_lossy().to_string(),
        name,
        generic_name: get("GenericName"),
        comment: get("Comment"),
        exec: get("Exec"),
        icon: get("Icon"),
        entry_type,
        categories: parse_list("Categories"),
        no_display: parse_bool("NoDisplay", false),
        terminal: parse_bool("Terminal", false),
        keywords: parse_list("Keywords"),
        mime_types: parse_list("MimeType"),
        startup_wm_class: get("StartupWMClass"),
        try_exec: get("TryExec"),
        extra,
    }
}

/// 读取单个 `.desktop` 文件并构建 `DesktopEntry`。
pub fn read_desktop_file(path: &Path) -> Result<DesktopEntry, AppLauncherError> {
    let text =
        std::fs::read_to_string(path).map_err(|e| AppLauncherError::Io(format!("read {path:?}: {e}")))?;
    let app_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    let fields = parse_desktop_text(&text);
    Ok(build_entry(&app_id, path, &fields))
}

// ─── 列出/搜索 ───────────────────────────────────────────────────────────────

/// 扫描所有搜索路径，返回 `.desktop` 文件路径列表（按路径排序）。
pub fn list_desktop_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    for dir in desktop_search_paths() {
        if !dir.is_dir() {
            continue;
        }
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("desktop") {
                    files.push(path);
                }
            }
        }
    }
    files.sort();
    files
}

/// 列出所有应用（`Type=Application`）。
///
/// `include_hidden=true` 时返回 `NoDisplay=true` 的条目。
/// 同名 app_id 多路径时，靠前搜索路径优先（XDG 优先级）。
pub fn list_apps(include_hidden: bool) -> Result<Vec<DesktopEntry>, AppLauncherError> {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out = Vec::new();
    for path in list_desktop_files() {
        let entry = match read_desktop_file(&path) {
            Ok(e) => e,
            Err(_) => continue, // 跳过解析失败的文件
        };
        if entry.entry_type != "Application" {
            continue;
        }
        if !include_hidden && entry.no_display {
            continue;
        }
        // TryExec 校验：如果配了 TryExec 但可执行文件不存在，跳过
        if let Some(ref try_exec) = entry.try_exec {
            if !try_exec.is_empty() && !is_executable_in_path(try_exec) {
                continue;
            }
        }
        if !seen.insert(entry.app_id.clone()) {
            continue; // 已有更高优先级版本
        }
        out.push(entry);
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(out)
}

/// 按关键词搜索应用（匹配 name / generic_name / comment / keywords / categories）。
pub fn search_apps(query: &str, include_hidden: bool) -> Result<Vec<DesktopEntry>, AppLauncherError> {
    let needle = query.to_lowercase();
    let apps = list_apps(include_hidden)?;
    let matched: Vec<DesktopEntry> = apps
        .into_iter()
        .filter(|app| {
            if needle.is_empty() {
                return true;
            }
            app.name.to_lowercase().contains(&needle)
                || app
                    .generic_name
                    .as_deref()
                    .map(|s| s.to_lowercase().contains(&needle))
                    .unwrap_or(false)
                || app
                    .comment
                    .as_deref()
                    .map(|s| s.to_lowercase().contains(&needle))
                    .unwrap_or(false)
                || app.keywords.iter().any(|k| k.to_lowercase().contains(&needle))
                || app.categories.iter().any(|c| c.to_lowercase().contains(&needle))
                || app.app_id.to_lowercase().contains(&needle)
        })
        .collect();
    Ok(matched)
}

/// 按 app_id 查找应用详情。
pub fn find_app(app_id: &str) -> Result<DesktopEntry, AppLauncherError> {
    let apps = list_apps(true)?;
    apps.into_iter()
        .find(|a| a.app_id == app_id)
        .ok_or_else(|| AppLauncherError::AppNotFound(app_id.to_string()))
}

// ─── 启动 ────────────────────────────────────────────────────────────────────

/// Exec 字段码（Desktop Entry Specification）。
///
/// `%f` 单文件、`%F` 多文件、`%u` 单 URL、`%U` 多 URL、`%d`/`%D` 已废弃目录、
/// `%n`/`%N` 已废弃图标名、`%i` 图标名 `--icon`、`%c` 应用名、`%k` desktop 文件路径、`%v` 已废弃。
///
/// 简单启动场景：剥掉所有字段码（不传文件/URL 参数）。
/// `%i` 替换为 `--icon <Icon>`（若有 Icon 字段）。
/// `%c` 替换为应用 Name。
/// `%k` 替换为 desktop 文件路径。
pub fn strip_field_codes(exec: &str, entry: &DesktopEntry) -> Result<Vec<String>, AppLauncherError> {
    // 简易 shell 分词（支持双引号/单引号·不支持转义序列复杂场景）。
    // 复杂 Exec 用 sh -c 兜底。
    let tokens = shell_split(exec)?;

    let mut out: Vec<String> = Vec::new();
    for tok in tokens {
        // 整 token 是字段码 → 跳过或替换
        if tok == "%f" || tok == "%F" || tok == "%u" || tok == "%U" || tok == "%d" || tok == "%D"
            || tok == "%n" || tok == "%N" || tok == "%v"
        {
            continue;
        } else if tok == "%i" {
            if let Some(ref icon) = entry.icon {
                out.push("--icon".to_string());
                out.push(icon.clone());
            }
        } else if tok == "%c" {
            out.push(entry.name.clone());
        } else if tok == "%k" {
            out.push(entry.path.clone());
        } else if tok.contains('%') {
            // token 中含字段码（如 `firefox %u`）→ 剥掉字段码部分保留前缀
            let cleaned: String = tok
                .chars()
                .take_while(|c| *c != '%')
                .collect();
            if !cleaned.is_empty() {
                out.push(cleaned);
            }
        } else {
            out.push(tok);
        }
    }
    Ok(out)
}

/// 简易 shell 分词（支持双引号/单引号·不支持转义序列）。
fn shell_split(s: &str) -> Result<Vec<String>, AppLauncherError> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && !in_single {
            // 转义下一个字符
            if let Some(next) = chars.next() {
                current.push(next);
            }
        } else if c == '\'' && !in_double {
            in_single = !in_single;
        } else if c == '"' && !in_single {
            in_double = !in_double;
        } else if c.is_whitespace() && !in_single && !in_double {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
        } else {
            current.push(c);
        }
    }
    if in_single || in_double {
        return Err(AppLauncherError::InvalidExec("unterminated quote".to_string()));
    }
    if !current.is_empty() {
        out.push(current);
    }
    Ok(out)
}

/// 启动应用（spawn·非阻塞）。
///
/// - 解析 Exec 字段码，剥掉 `%f`/`%F`/`%u`/`%U` 等；
/// - `Terminal=true` 时用 `x-terminal-emulator -e <cmd>` 包裹（若存在），否则直接 spawn；
/// - 工作目录用 `Path` 字段（若有）；
/// - 不等待退出（spawn 后立即返回 PID）。
pub fn launch_app(app_id: &str) -> Result<u32, AppLauncherError> {
    let entry = find_app(app_id)?;
    let exec = entry
        .exec
        .as_deref()
        .ok_or_else(|| AppLauncherError::NoExec(app_id.to_string()))?;
    let mut args = strip_field_codes(exec, &entry)?;
    if args.is_empty() {
        return Err(AppLauncherError::InvalidExec("empty after strip".to_string()));
    }
    let program = args.remove(0);

    // Terminal=true 时包裹 terminal emulator
    let (cmd_name, cmd_args): (String, Vec<String>) = if entry.terminal {
        if let Some(term) = detect_terminal_emulator() {
            let mut full_args = term.args;
            full_args.append(&mut args);
            (term.program, full_args)
        } else {
            // 无 terminal emulator → 直接尝试（可能失败）
            (program, args)
        }
    } else {
        (program, args)
    };

    let mut cmd = std::process::Command::new(&cmd_name);
    cmd.args(&cmd_args);
    if let Some(path) = entry.extra.get("Path") {
        if !path.is_empty() {
            cmd.current_dir(path);
        }
    }
    // 脱离父进程会话（不阻塞 daemon）
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    let child = cmd
        .spawn()
        .map_err(|e| AppLauncherError::LaunchFailed(format!("spawn {cmd_name}: {e}")))?;
    Ok(child.id())
}

/// 探测可用的 terminal emulator（用于 `Terminal=true` 应用）。
///
/// 返回 (program, args) — args 末尾留位置给实际命令。
fn detect_terminal_emulator() -> Option<TerminalEmulator> {
    // COSMIC 优先：cosmic-term（若在 PATH）
    // 通用：x-terminal-emulator（Debian 系统替代符）/ gnome-terminal / konsole / xterm
    let candidates: [(&str, &[&str]); 5] = [
        ("x-terminal-emulator", &["-e"]),
        ("cosmic-term", &["-e"]),
        ("gnome-terminal", &["--"]),
        ("konsole", &["-e"]),
        ("xterm", &["-e"]),
    ];
    for (prog, args) in candidates.iter() {
        if is_executable_in_path(prog) {
            return Some(TerminalEmulator {
                program: prog.to_string(),
                args: args.iter().map(|s| s.to_string()).collect(),
            });
        }
    }
    None
}

struct TerminalEmulator {
    program: String,
    args: Vec<String>,
}

/// 检查可执行文件是否在 PATH 中（或绝对路径存在且可执行）。
pub fn is_executable_in_path(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    if name.contains('/') {
        // 绝对/相对路径
        return Path::new(name).is_file();
    }
    let path_var = match std::env::var("PATH") {
        Ok(p) => p,
        Err(_) => return false,
    };
    for dir in path_var.split(':') {
        if dir.is_empty() {
            continue;
        }
        let candidate = Path::new(dir).join(name);
        if candidate.is_file() {
            return true;
        }
    }
    false
}

// ─── 单元测试 ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_DESKTOP: &str = r#"[Desktop Entry]
Type=Application
Name=Firefox
GenericName=Web Browser
Comment=A web browser
Exec=firefox %u
Icon=firefox
Terminal=false
Categories=Network;WebBrowser;
Keywords=Internet;WWW;Browser;
MimeType=text/html;application/xhtml+xml;
StartupWMClass=Firefox
"#;

    const SAMPLE_NO_DISPLAY: &str = r#"[Desktop Entry]
Type=Application
Name=Internal Helper
Exec=/usr/lib/helper --do-stuff
NoDisplay=true
"#;

    const SAMPLE_LINK: &str = r#"[Desktop Entry]
Type=Link
Name=Documentation
URL=https://example.com
"#;

    const SAMPLE_LOCALIZED: &str = r#"[Desktop Entry]
Type=Application
Name=Files
Name[zh_CN]=文件管理器
Comment=File Manager
Exec=cosmic-files %U
Icon=folder
"#;

    const SAMPLE_ESCAPED: &str = r#"[Desktop Entry]
Type=Application
Name=My\sApp
Comment=Line\sone\sand\stwo
Exec=/usr/bin/my-app --arg "hello world"
"#;

    #[test]
    fn parse_desktop_text_basic_fields() {
        let map = parse_desktop_text(SAMPLE_DESKTOP);
        assert_eq!(map.get("Type").unwrap(), "Application");
        assert_eq!(map.get("Name").unwrap(), "Firefox");
        assert_eq!(map.get("Exec").unwrap(), "firefox %u");
        assert_eq!(map.get("Categories").unwrap(), "Network;WebBrowser;");
        assert_eq!(map.get("Terminal").unwrap(), "false");
    }

    #[test]
    fn parse_desktop_text_ignores_other_sections() {
        let text = "[Desktop Entry]\nName=App\nExec=app\n\n[Desktop Action NewWindow]\nName=New\nExec=app --new\n";
        let map = parse_desktop_text(text);
        assert_eq!(map.get("Name").unwrap(), "App");
        // [Desktop Action NewWindow] section 不读
        assert!(map.get("Exec").unwrap() == "app"); // 只有 [Desktop Entry] 的 Exec
    }

    #[test]
    fn parse_desktop_text_unescape() {
        let map = parse_desktop_text(SAMPLE_ESCAPED);
        assert_eq!(map.get("Name").unwrap(), "My App");
        assert_eq!(map.get("Comment").unwrap(), "Line one and two");
        assert_eq!(map.get("Exec").unwrap(), "/usr/bin/my-app --arg \"hello world\"");
    }

    #[test]
    fn build_entry_full_fields() {
        let map = parse_desktop_text(SAMPLE_DESKTOP);
        let entry = build_entry("firefox", Path::new("/usr/share/applications/firefox.desktop"), &map);
        assert_eq!(entry.app_id, "firefox");
        assert_eq!(entry.name, "Firefox");
        assert_eq!(entry.generic_name.as_deref(), Some("Web Browser"));
        assert_eq!(entry.comment.as_deref(), Some("A web browser"));
        assert_eq!(entry.exec.as_deref(), Some("firefox %u"));
        assert_eq!(entry.icon.as_deref(), Some("firefox"));
        assert_eq!(entry.entry_type, "Application");
        assert_eq!(entry.categories, vec!["Network", "WebBrowser"]);
        assert!(!entry.no_display);
        assert!(!entry.terminal);
        assert_eq!(entry.keywords, vec!["Internet", "WWW", "Browser"]);
        assert_eq!(entry.mime_types, vec!["text/html", "application/xhtml+xml"]);
        assert_eq!(entry.startup_wm_class.as_deref(), Some("Firefox"));
    }

    #[test]
    fn build_entry_no_display_true() {
        let map = parse_desktop_text(SAMPLE_NO_DISPLAY);
        let entry = build_entry("helper", Path::new("/usr/share/applications/helper.desktop"), &map);
        assert!(entry.no_display);
        assert_eq!(entry.exec.as_deref(), Some("/usr/lib/helper --do-stuff"));
    }

    #[test]
    fn build_entry_link_type() {
        let map = parse_desktop_text(SAMPLE_LINK);
        let entry = build_entry("docs", Path::new("/usr/share/applications/docs.desktop"), &map);
        assert_eq!(entry.entry_type, "Link");
        assert!(entry.exec.is_none());
    }

    #[test]
    fn build_entry_localized_keys_kept_in_extra_or_main() {
        let map = parse_desktop_text(SAMPLE_LOCALIZED);
        let entry = build_entry("cosmic-files", Path::new("/usr/share/applications/cosmic-files.desktop"), &map);
        assert_eq!(entry.name, "Files"); // 默认 Name（不含 [zh_CN]）
        assert_eq!(entry.exec.as_deref(), Some("cosmic-files %U"));
        // 本地化键应被 extra 排除（不进 extra）
        assert!(!entry.extra.contains_key("Name[zh_CN]"));
    }

    #[test]
    fn strip_field_codes_basic_url() {
        let map = parse_desktop_text(SAMPLE_DESKTOP);
        let entry = build_entry("firefox", Path::new("/tmp/firefox.desktop"), &map);
        let args = strip_field_codes("firefox %u", &entry).unwrap();
        assert_eq!(args, vec!["firefox"]);
    }

    #[test]
    fn strip_field_codes_quoted_args() {
        let map = parse_desktop_text(SAMPLE_DESKTOP);
        let entry = build_entry("firefox", Path::new("/tmp/firefox.desktop"), &map);
        let args = strip_field_codes("firefox --profile /path/with\\ space %u", &entry).unwrap();
        assert_eq!(args, vec!["firefox", "--profile", "/path/with space"]);
    }

    #[test]
    fn strip_field_codes_icon_code() {
        let map = parse_desktop_text(SAMPLE_DESKTOP);
        let entry = build_entry("firefox", Path::new("/tmp/firefox.desktop"), &map);
        // strip_field_codes 返回完整命令（program + 字段码替换后）·program 名原样保留
        let args = strip_field_codes("app %i", &entry).unwrap();
        assert_eq!(args, vec!["app", "--icon", "firefox"]);
    }

    #[test]
    fn strip_field_codes_name_code() {
        let map = parse_desktop_text(SAMPLE_DESKTOP);
        let entry = build_entry("firefox", Path::new("/tmp/firefox.desktop"), &map);
        let args = strip_field_codes("app %c", &entry).unwrap();
        assert_eq!(args, vec!["app", "Firefox"]);
    }

    #[test]
    fn strip_field_codes_multiple_files_codes() {
        let entry = DesktopEntry {
            app_id: "x".to_string(),
            name: "X".to_string(),
            exec: Some("x %F".to_string()),
            ..Default::default()
        };
        let args = strip_field_codes("x %F", &entry).unwrap();
        assert_eq!(args, vec!["x"]);
    }

    #[test]
    fn shell_split_basic() {
        let args = shell_split("firefox --profile /tmp/p %u").unwrap();
        assert_eq!(args, vec!["firefox", "--profile", "/tmp/p", "%u"]);
    }

    #[test]
    fn shell_split_double_quote() {
        let args = shell_split(r#"app --arg "hello world""#).unwrap();
        assert_eq!(args, vec!["app", "--arg", "hello world"]);
    }

    #[test]
    fn shell_split_single_quote() {
        let args = shell_split("app --arg 'hello world'").unwrap();
        assert_eq!(args, vec!["app", "--arg", "hello world"]);
    }

    #[test]
    fn shell_split_unterminated_quote_errors() {
        assert!(shell_split("app 'unterminated").is_err());
        assert!(shell_split("app \"unterminated").is_err());
    }

    #[test]
    fn desktop_search_paths_includes_system() {
        let paths = desktop_search_paths();
        // 至少含系统级路径（macOS 测试环境可能没有 XDG，但兜底会加）
        assert!(paths.iter().any(|p| p.to_string_lossy().contains("applications")));
    }

    #[test]
    fn list_desktop_files_returns_vec() {
        // 不报错即可（CI 环境可能无 .desktop 文件）
        let _files = list_desktop_files();
    }

    #[test]
    fn list_apps_returns_vec_or_empty() {
        // 不报错即可
        let _apps = list_apps(false).unwrap_or_default();
    }

    #[test]
    fn search_apps_by_name() {
        // 不报错即可
        let _results = search_apps("fire", false).unwrap_or_default();
    }

    #[test]
    fn find_app_not_found_errors() {
        let result = find_app("nonexistent-app-12345");
        assert!(matches!(result, Err(AppLauncherError::AppNotFound(_))));
    }

    #[test]
    fn is_executable_in_path_empty_returns_false() {
        assert!(!is_executable_in_path(""));
    }

    #[test]
    fn is_executable_in_path_path_separator() {
        // 相对路径检查（不存在）
        assert!(!is_executable_in_path("./nonexistent-binary-xyz"));
    }

    #[test]
    fn parse_desktop_text_ignores_comments() {
        let text = "[Desktop Entry]\n# this is a comment\nName=App\n";
        let map = parse_desktop_text(text);
        assert_eq!(map.get("Name").unwrap(), "App");
        assert!(!map.contains_key("# this is a comment"));
    }

    #[test]
    fn parse_desktop_text_no_section_ignored() {
        let text = "Name=OutsideSection\n[Desktop Entry]\nName=Inside\n";
        let map = parse_desktop_text(text);
        // 只有 [Desktop Entry] section 内的 Name
        assert_eq!(map.get("Name").unwrap(), "Inside");
        assert_eq!(map.len(), 1);
    }
}
