//! 桌面启动器：打开终端 / 系统设置 / 浏览器 / 文件管理器 / IM。
//!
//! 失败必须返回**人类可读中文**原因，供 UI 错误条展示（禁止静默）。

use std::path::Path;
use std::process::Command;

/// 尝试执行候选命令列表；全部失败则返回合并错误。
fn try_commands(label: &str, candidates: &[(&str, &[&str])]) -> Result<String, String> {
    let mut errors = Vec::new();
    for (bin, args) in candidates {
        match Command::new(bin).args(*args).spawn() {
            Ok(_child) => {
                return Ok(format!("已启动 {label}（{bin}）"));
            }
            Err(e) => {
                errors.push(format!("{bin}: {e}"));
            }
        }
    }
    // gio launch .desktop 回退
    Err(format!(
        "无法打开{label}：{}",
        errors.join("；")
    ))
}

fn try_desktop_files(label: &str, desktops: &[&str]) -> Result<String, String> {
    let mut errors = Vec::new();
    for d in desktops {
        // absolute paths first
        let paths = [
            format!("/usr/share/applications/{d}"),
            format!("/usr/local/share/applications/{d}"),
        ];
        for p in &paths {
            if !Path::new(p).is_file() {
                continue;
            }
            match Command::new("gio").args(["launch", p]).spawn() {
                Ok(_) => return Ok(format!("已启动 {label}（{p}）")),
                Err(e) => errors.push(format!("gio launch {p}: {e}")),
            }
            match Command::new("gtk-launch").arg(d.trim_end_matches(".desktop")).spawn() {
                Ok(_) => return Ok(format!("已启动 {label}（gtk-launch {d}）")),
                Err(e) => errors.push(format!("gtk-launch {d}: {e}")),
            }
        }
        // bare desktop id
        match Command::new("gtk-launch")
            .arg(d.trim_end_matches(".desktop"))
            .spawn()
        {
            Ok(_) => return Ok(format!("已启动 {label}（gtk-launch）")),
            Err(e) => errors.push(format!("gtk-launch {d}: {e}")),
        }
    }
    Err(format!(
        "无法打开{label}（无可用 .desktop）：{}",
        if errors.is_empty() {
            "未找到应用文件".into()
        } else {
            errors.join("；")
        }
    ))
}

/// 打开 COSMIC 终端。
pub fn open_terminal() -> Result<String, String> {
    match try_commands(
        "终端",
        &[
            ("cosmic-term", &[]),
            ("kgx", &[]),
            ("gnome-terminal", &[]),
            ("x-terminal-emulator", &[]),
            ("xterm", &[]),
        ],
    ) {
        Ok(s) => Ok(s),
        Err(e1) => match try_desktop_files(
            "终端",
            &[
                "com.system76.CosmicTerm.desktop",
                "cosmic-term.desktop",
                "org.gnome.Terminal.desktop",
            ],
        ) {
            Ok(s) => Ok(s),
            Err(e2) => Err(format!("{e1}；{e2}")),
        },
    }
}

/// 打开系统设置（优先网络相关入口）。
pub fn open_system_settings() -> Result<String, String> {
    match try_commands(
        "系统设置",
        &[
            ("cosmic-settings", &[]),
            ("cosmic-settings", &["network"]),
            ("gnome-control-center", &["network"]),
        ],
    ) {
        Ok(s) => Ok(s),
        Err(e1) => match try_desktop_files(
            "系统设置",
            &[
                "com.system76.CosmicSettings.desktop",
                "cosmic-settings.desktop",
                "org.gnome.Settings.desktop",
            ],
        ) {
            Ok(s) => Ok(s),
            Err(e2) => Err(format!("{e1}；{e2}")),
        },
    }
}

/// 打开文件管理器。
pub fn open_files() -> Result<String, String> {
    match try_commands(
        "文件管理器",
        &[
            ("cosmic-files", &[]),
            ("nautilus", &[]),
            ("thunar", &[]),
            ("xdg-open", &["$HOME"]),
        ],
    ) {
        Ok(s) => Ok(s),
        Err(e1) => match try_desktop_files(
            "文件管理器",
            &[
                "com.system76.CosmicFiles.desktop",
                "cosmic-files.desktop",
                "org.gnome.Nautilus.desktop",
            ],
        ) {
            Ok(s) => Ok(s),
            Err(e2) => Err(format!("{e1}；{e2}")),
        },
    }
}

/// 打开浏览器（优先 Chromium 产品包，再 xdg-open https://）。
pub fn open_browser() -> Result<String, String> {
    match try_commands(
        "浏览器",
        &[
            ("chromium", &["https://www.aiagentnet.cloud/"]),
            ("chromium-browser", &["https://www.aiagentnet.cloud/"]),
            ("google-chrome", &["https://www.aiagentnet.cloud/"]),
            ("firefox", &["https://www.aiagentnet.cloud/"]),
            ("xdg-open", &["https://www.aiagentnet.cloud/"]),
        ],
    ) {
        Ok(s) => Ok(s),
        Err(e) => Err(e),
    }
}

/// 打开预装 IM 客户端（二进制或深链）。
pub fn open_im_app() -> Result<String, String> {
    // 先试预装二进制
    match try_commands(
        "IM",
        &[
            ("agentnet-im-app", &[]),
            ("agentnet-im", &[]),
        ],
    ) {
        Ok(s) => Ok(s),
        Err(e1) => {
            // 深链回退
            match crate::deep_link::open_im_deep_link("agentnet-im://avatar-field") {
                Ok(url) => Ok(format!("已通过深链打开 IM：{url}")),
                Err(e2) => Err(format!(
                    "无法打开 IM 分身场：{e1}；深链失败：{e2}"
                )),
            }
        }
    }
}

/// 复制文本到剪贴板（wl-copy → xclip → xsel → 写临时文件提示）。
pub fn copy_to_clipboard(text: &str) -> Result<String, String> {
    if text.trim().is_empty() {
        return Err("复制失败：内容为空".into());
    }
    // wl-copy
    if let Ok(mut child) = Command::new("wl-copy").stdin(std::process::Stdio::piped()).spawn() {
        use std::io::Write;
        if let Some(mut stdin) = child.stdin.take() {
            if stdin.write_all(text.as_bytes()).is_ok() {
                drop(stdin);
                if child.wait().map(|s| s.success()).unwrap_or(false) {
                    return Ok("已复制到剪贴板".into());
                }
            }
        }
    }
    // xclip
    if let Ok(mut child) = Command::new("xclip")
        .args(["-selection", "clipboard"])
        .stdin(std::process::Stdio::piped())
        .spawn()
    {
        use std::io::Write;
        if let Some(mut stdin) = child.stdin.take() {
            if stdin.write_all(text.as_bytes()).is_ok() {
                drop(stdin);
                if child.wait().map(|s| s.success()).unwrap_or(false) {
                    return Ok("已复制到剪贴板".into());
                }
            }
        }
    }
    // xsel
    if let Ok(mut child) = Command::new("xsel")
        .args(["--clipboard", "--input"])
        .stdin(std::process::Stdio::piped())
        .spawn()
    {
        use std::io::Write;
        if let Some(mut stdin) = child.stdin.take() {
            if stdin.write_all(text.as_bytes()).is_ok() {
                drop(stdin);
                if child.wait().map(|s| s.success()).unwrap_or(false) {
                    return Ok("已复制到剪贴板".into());
                }
            }
        }
    }
    Err(format!(
        "复制失败：未找到 wl-copy/xclip/xsel。请手动复制：{text}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_terminal_returns_structured_result() {
        // 无显示环境时仍应返回 Ok 或 Err 字符串，不得 panic
        let r = open_terminal();
        match r {
            Ok(s) => assert!(s.contains("终端") || s.contains("启动")),
            Err(e) => assert!(e.contains("终端") || e.contains("无法")),
        }
    }

    #[test]
    fn copy_empty_fails() {
        assert!(copy_to_clipboard("").is_err());
        assert!(copy_to_clipboard("   ").is_err());
    }

    #[test]
    fn open_im_prefers_scheme_or_binary() {
        let r = open_im_app();
        // 可能无 DISPLAY；只要求有中文可读结果
        let s = match r {
            Ok(s) => s,
            Err(e) => e,
        };
        assert!(s.contains("IM") || s.contains("深链") || s.contains("agentnet"));
    }
}
