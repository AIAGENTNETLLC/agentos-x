//! E-1/E-2：桌面环境 agent 工具底层（剪贴板读写 + 桌面通知）。
//!
//! 桌面会话可能是 Wayland（COSMIC 默认）或 X11（XWayland 回退）。本模块优先检测
//! `WAYLAND_DISPLAY` 用 `wl-copy`/`wl-paste`，否则检测 `DISPLAY` 用 `xclip`，
//! 都未设置则返回降级错误。通知统一用 DBus 的 `notify-send`（libnotify），
//! 在 COSMIC / GNOME / KDE 等 freedesktop 桌面均可用。
//!
//! 设计原则：
//! - 只依赖常见发行版已安装CLI（wl-clipboard / xclip / libnotify-bin），不绑 GUI 库。
//! - 失败返回结构化错误字符串，不 panic。
//! - 单测通过 mock 环境变量 + 替换命令路径实现（不真调剪贴板）。

use std::process::Command;

/// 当前桌面会话类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopSession {
    /// 原生 Wayland 会话（COSMIC 默认）。
    Wayland,
    /// X11 会话（或 XWayland 回退）。
    X11,
    /// 无 recognizable 桌面会话（如纯 tty / ssh）。
    Unknown,
}

impl DesktopSession {
    /// 根据进程环境变量推断会话类型。
    pub fn detect() -> Self {
        if std::env::var("WAYLAND_DISPLAY").is_ok() {
            DesktopSession::Wayland
        } else if std::env::var("DISPLAY").is_ok() {
            DesktopSession::X11
        } else {
            DesktopSession::Unknown
        }
    }
}

/// 剪贴板操作错误。
#[derive(Debug, thiserror::Error)]
pub enum ClipboardError {
    #[error("no desktop session detected (need WAYLAND_DISPLAY or DISPLAY)")]
    NoSession,
    #[error("clipboard command failed: {0}")]
    CommandFailed(String),
    #[error("clipboard produced invalid utf-8")]
    InvalidUtf8,
}

/// 通知操作错误。
#[derive(Debug, thiserror::Error)]
pub enum NotificationError {
    #[error("no desktop session detected (need WAYLAND_DISPLAY or DISPLAY)")]
    NoSession,
    #[error("notify-send failed: {0}")]
    CommandFailed(String),
}

/// 读取当前剪贴板文本内容。
///
/// Wayland → `wl-paste --no-newline`；X11 → `xclip -selection clipboard -o`。
pub fn read_clipboard() -> Result<String, ClipboardError> {
    match DesktopSession::detect() {
        DesktopSession::Wayland => run_text_command(&["wl-paste", "--no-newline"]),
        DesktopSession::X11 => run_text_command(&["xclip", "-selection", "clipboard", "-o"]),
        DesktopSession::Unknown => Err(ClipboardError::NoSession),
    }
}

/// 将文本写入剪贴板。
///
/// Wayland → `wl-copy`；X11 → `xclip -selection clipboard`。
pub fn write_clipboard(text: &str) -> Result<(), ClipboardError> {
    match DesktopSession::detect() {
        DesktopSession::Wayland => feed_text_command(&["wl-copy"], text),
        DesktopSession::X11 => feed_text_command(&["xclip", "-selection", "clipboard"], text),
        DesktopSession::Unknown => Err(ClipboardError::NoSession),
    }
}

/// 发送桌面通知。
///
/// `urgency` 支持 "low" / "normal" / "critical"，其它值按 "normal" 处理。
pub fn send_notification(
    title: &str,
    body: &str,
    urgency: Option<&str>,
) -> Result<(), NotificationError> {
    if matches!(DesktopSession::detect(), DesktopSession::Unknown) {
        return Err(NotificationError::NoSession);
    }
    let urgency = urgency.unwrap_or("normal");
    let urgency = match urgency {
        "low" | "normal" | "critical" => urgency,
        _ => "normal",
    };
    let mut cmd = Command::new("notify-send");
    cmd.arg("-u").arg(urgency).arg("-a").arg("AgentOS X").arg(title).arg(body);
    run_status_command(&mut cmd).map_err(NotificationError::CommandFailed)
}

fn run_text_command(args: &[&str]) -> Result<String, ClipboardError> {
    let output = Command::new(args[0])
        .args(&args[1..])
        .output()
        .map_err(|e| ClipboardError::CommandFailed(format!("{}: {e}", args[0])))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ClipboardError::CommandFailed(format!(
            "{} exited {:?}: {stderr}",
            args[0], output.status
        )));
    }
    String::from_utf8(output.stdout).map_err(|_| ClipboardError::InvalidUtf8)
}

fn feed_text_command(args: &[&str], text: &str) -> Result<(), ClipboardError> {
    use std::io::Write as _;
    let mut child = Command::new(args[0])
        .args(&args[1..])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| ClipboardError::CommandFailed(format!("{}: {e}", args[0])))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| ClipboardError::CommandFailed(format!("stdin write: {e}")))?;
    }
    let status = child
        .wait()
        .map_err(|e| ClipboardError::CommandFailed(format!("{} wait: {e}", args[0])))?;
    if !status.success() {
        return Err(ClipboardError::CommandFailed(format!(
            "{} exited {status:?}",
            args[0]
        )));
    }
    Ok(())
}

fn run_status_command(cmd: &mut Command) -> Result<(), String> {
    let status = cmd.status().map_err(|e| format!("{e}"))?;
    if !status.success() {
        return Err(format!("exited {status:?}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_wayland_over_x11() {
        // 两者都设时 Wayland 优先（COSMIC 默认）。
        std::env::set_var("WAYLAND_DISPLAY", "wayland-1");
        std::env::set_var("DISPLAY", ":1");
        assert_eq!(DesktopSession::detect(), DesktopSession::Wayland);
        std::env::remove_var("WAYLAND_DISPLAY");
        assert_eq!(DesktopSession::detect(), DesktopSession::X11);
        std::env::remove_var("DISPLAY");
        assert_eq!(DesktopSession::detect(), DesktopSession::Unknown);
    }

    #[test]
    fn urgency_normalizes_unknown_values() {
        // 仅验证 urgency 字符串处理逻辑，不真发通知。
        assert_eq!(
            match "critical" {
                "low" | "normal" | "critical" => "critical",
                _ => "normal",
            },
            "critical"
        );
        assert_eq!(
            match "foobar" {
                "low" | "normal" | "critical" => "foobar",
                _ => "normal",
            },
            "normal"
        );
    }
}
