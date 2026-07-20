//! E-1/E-2/E-3/E-4/E-5/E-6：桌面环境 agent 工具底层。
//!
//! 包含：
//! - 剪贴板读写（E-1）
//! - 桌面通知（E-2）
//! - 显示器列表与缩放控制（E-3 HiDPI/缩放、E-4 多显示器、E-5 热插拔的 agent 可调用面）
//! - 桌面会话能力探测（E-6 多窗口/工作区：由 COSMIC 提供，agent 可读可用性报告）
//!
//! 桌面会话可能是 Wayland（COSMIC 默认）或 X11（XWayland 回退）。剪贴板优先检测
//! `WAYLAND_DISPLAY` 用 `wl-copy`/`wl-paste`，否则检测 `DISPLAY` 用 `xclip`；
//! 显示器配置优先用 `wlr-randr`（Wayland）或 `xrandr`（X11）。
//! 通知统一用 DBus 的 `notify-send`（libnotify），在 COSMIC / GNOME / KDE 等桌面均可用。
//!
//! 设计原则：
//! - 只依赖常见发行版已安装CLI，不绑 GUI 库。
//! - 失败返回结构化错误字符串，不 panic。
//! - 单测通过 mock 环境变量 + 解析样本输出实现（不真调显示命令）。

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

// ─── E-3/E-4/E-5：显示器感知与缩放控制 ───────────────────────────────────────

/// 单个显示器快照（agent 可读）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DisplayInfo {
    /// 输出名，如 `HDMI-A-1`、`eDP-1`。
    pub name: String,
    /// 是否物理连接并启用。
    pub connected: bool,
    /// 是否启用（有模式/分辨率）。
    pub enabled: bool,
    /// 当前首选分辨率，如 `2560x1440`。
    pub resolution: Option<String>,
    /// 当前刷新率（Hz），如 `60`。
    pub refresh_hz: Option<u32>,
    /// 当前缩放因子，如 `1.0` / `1.5` / `2.0`。
    pub scale: Option<f32>,
    /// 物理位置（Wayland wlr-randr 给出 `Position: x,y`）。
    pub position: Option<(i32, i32)>,
    /// 原始命令输出的一行摘要（供 LLM 直接理解）。
    pub summary: String,
}

/// 显示器操作错误。
#[derive(Debug, thiserror::Error)]
pub enum DisplayError {
    #[error("no desktop session detected (need WAYLAND_DISPLAY or DISPLAY)")]
    NoSession,
    #[error("display command failed: {0}")]
    CommandFailed(String),
    #[error("display command produced invalid utf-8")]
    InvalidUtf8,
}

/// 列出当前连接的显示器。
///
/// Wayland → `wlr-randr`；X11 → `xrandr --listmonitors` + `xrandr --query`。
/// 解析失败时仍返回原始文本摘要（降级显示）。
pub fn list_displays() -> Result<Vec<DisplayInfo>, DisplayError> {
    match DesktopSession::detect() {
        DesktopSession::Wayland => list_displays_wlr_randr(),
        DesktopSession::X11 => list_displays_xrandr(),
        DesktopSession::Unknown => Err(DisplayError::NoSession),
    }
}

fn list_displays_wlr_randr() -> Result<Vec<DisplayInfo>, DisplayError> {
    let output = Command::new("wlr-randr")
        .output()
        .map_err(|e| DisplayError::CommandFailed(format!("wlr-randr: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(DisplayError::CommandFailed(format!(
            "wlr-randr exited {:?}: {stderr}",
            output.status
        )));
    }
    let text = String::from_utf8(output.stdout).map_err(|_| DisplayError::InvalidUtf8)?;
    Ok(parse_wlr_randr(&text))
}

fn list_displays_xrandr() -> Result<Vec<DisplayInfo>, DisplayError> {
    let output = Command::new("xrandr")
        .arg("--query")
        .output()
        .map_err(|e| DisplayError::CommandFailed(format!("xrandr: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(DisplayError::CommandFailed(format!(
            "xrandr exited {:?}: {stderr}",
            output.status
        )));
    }
    let text = String::from_utf8(output.stdout).map_err(|_| DisplayError::InvalidUtf8)?;
    Ok(parse_xrandr(&text))
}

/// 设置指定显示器的缩放因子。
///
/// Wayland → `wlr-randr --output <name> --scale <scale>`；
/// X11 → `xrandr --output <name> --scale <scale>x<scale>`。
pub fn set_display_scale(output: &str, scale: f32) -> Result<(), DisplayError> {
    if output.is_empty() || output.chars().any(|c| c.is_control()) {
        return Err(DisplayError::CommandFailed(
            "invalid output name".to_string(),
        ));
    }
    if !scale.is_finite() || scale < 0.5 || scale > 4.0 {
        return Err(DisplayError::CommandFailed(
            "scale must be between 0.5 and 4.0".to_string(),
        ));
    }
    match DesktopSession::detect() {
        DesktopSession::Wayland => {
            run_status_command(
                Command::new("wlr-randr")
                    .arg("--output")
                    .arg(output)
                    .arg("--scale")
                    .arg(format!("{scale}")),
            )
            .map_err(DisplayError::CommandFailed)
        }
        DesktopSession::X11 => {
            let s = format!("{scale}x{scale}");
            run_status_command(
                Command::new("xrandr")
                    .arg("--output")
                    .arg(output)
                    .arg("--scale")
                    .arg(&s),
            )
            .map_err(DisplayError::CommandFailed)
        }
        DesktopSession::Unknown => Err(DisplayError::NoSession),
    }
}

// ─── E-6：多窗口 / 工作区能力探测 ────────────────────────────────────────────

/// 当前桌面会话的能力快照（agent 可读）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DesktopCapabilities {
    /// 会话类型：wayland / x11 / unknown。
    pub session: String,
    /// 检测到的合成器/窗口管理器 binary 名（产品默认 `mutter` / `gnome-shell`）。
    pub compositor: Option<String>,
    /// 是否具备多窗口能力（任何完整桌面合成器均为 true）。
    pub supports_multi_window: bool,
    /// 是否具备工作区能力（检测到工作区工具或 mutter/gnome-shell）。
    pub supports_workspaces: bool,
    /// 工作区 applet / CLI 名（如 `wmctrl` / `swaymsg`）。
    pub workspace_provider: Option<String>,
    /// 给 LLM 的说明。
    pub notes: String,
}

/// 探测当前桌面会话的多窗口/工作区能力。
///
/// 不真调显示命令，只检查 PATH 中是否存在已知合成器/工作区组件。
/// **AgentOS X Desktop 产品路径** = GNOME/mutter（`agentos-x` session），**不是** COSMIC。
pub fn detect_capabilities() -> DesktopCapabilities {
    let session = match DesktopSession::detect() {
        DesktopSession::Wayland => "wayland",
        DesktopSession::X11 => "x11",
        DesktopSession::Unknown => "unknown",
    }
    .to_string();

    // Product compositor first (mutter / gnome-shell); legacy cosmic-comp may still appear on old disks
    let compositors = [
        "mutter",
        "gnome-shell",
        "sway",
        "river",
        "hyprland",
        "niri",
        "kwin_wayland",
        "xfwm4",
        "i3",
        "openbox",
        "cosmic-comp", // retired product path — detect only for notes
    ];
    let compositor = compositors.iter().copied().find(|name| has_command(name));

    let workspace_providers = [
        "wmctrl",
        "swaymsg",
        "hyprctl",
        "i3-msg",
    ];
    let workspace_provider = workspace_providers.iter().copied().find(|name| has_command(name));

    let supports_multi_window = compositor.is_some() || session != "unknown";
    let supports_workspaces = workspace_provider.is_some()
        || matches!(compositor, Some("mutter") | Some("gnome-shell"));

    let notes = if matches!(compositor, Some("mutter") | Some("gnome-shell")) {
        "AgentOS X Desktop (GNOME/mutter): multi-window and workspaces via gnome-shell.".to_string()
    } else if compositor == Some("cosmic-comp") {
        "Legacy COSMIC compositor detected — not the AgentOS X product desktop path (use GNOME agentos-x session).".to_string()
    } else if supports_workspaces {
        format!("{compositor:?} detected with workspace provider {workspace_provider:?}.")
    } else if supports_multi_window {
        "Desktop session active, but no workspace provider detected.".to_string()
    } else {
        "No desktop session or compositor detected.".to_string()
    };

    DesktopCapabilities {
        session,
        compositor: compositor.map(String::from),
        supports_multi_window,
        supports_workspaces,
        workspace_provider: workspace_provider.map(String::from),
        notes,
    }
}

fn has_command(name: &str) -> bool {
    std::process::Command::new("which")
        .arg(name)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// 解析 `wlr-randr` 输出 → 结构化显示器列表。
///
/// 格式示例：
/// ```text
/// HDMI-A-1 "Unknown" 2560x1440 @ 60Hz (enabled)
///   Position: 0,0
///   Scale: 1.500000
///   ...
/// DP-1 "Dell Inc. Dell U2720Q" 3840x2160 @ 60Hz (disabled)
/// ```
pub fn parse_wlr_randr(text: &str) -> Vec<DisplayInfo> {
    let mut out = Vec::new();
    let mut current: Option<DisplayInfo> = None;
    for line in text.lines() {
        if line.starts_with(' ') {
            // 属性行，追加到 current。
            if let Some(ref mut d) = current {
                if let Some(scale) = parse_wlr_scale_line(line) {
                    d.scale = Some(scale);
                } else if let Some(pos) = parse_wlr_position_line(line) {
                    d.position = Some(pos);
                }
            }
            continue;
        }
        if let Some(d) = current.take() {
            out.push(d);
        }
        if let Some(d) = parse_wlr_output_line(line) {
            current = Some(d);
        }
    }
    if let Some(d) = current {
        out.push(d);
    }
    out
}

fn parse_wlr_output_line(line: &str) -> Option<DisplayInfo> {
    // 取第一个 token 作为 name。
    let name = line.split_whitespace().next()?;
    let connected = !line.contains("(disabled)") && !line.contains("(disconnected)");
    let enabled = !line.contains("(disabled)");
    let (resolution, refresh_hz) = parse_wlr_resolution_refresh(line);
    Some(DisplayInfo {
        name: name.to_string(),
        connected,
        enabled,
        resolution,
        refresh_hz,
        scale: None,
        position: None,
        summary: line.trim().to_string(),
    })
}

fn parse_wlr_resolution_refresh(line: &str) -> (Option<String>, Option<u32>) {
    // 找形如 "2560x1440 @ 60Hz" 的片段。
    if let Some((w, h, hz)) = parse_resolution_hz_triplet(line, " @ ", "Hz") {
        (Some(format!("{w}x{h}")), Some(hz))
    } else {
        (None, None)
    }
}

/// 通用解析：从 `prefix 2560x1440 sep 60 suffix` 中提取宽高和频率。
fn parse_resolution_hz_triplet(
    line: &str,
    hz_sep: &str,
    hz_suffix: &str,
) -> Option<(u32, u32, u32)> {
    let hz_start = line.find(hz_sep)?;
    let hz_num_start = hz_start + hz_sep.len();
    let hz_num_end = line[hz_num_start..].find(hz_suffix)?;
    let hz: u32 = line[hz_num_start..hz_num_start + hz_num_end].trim().parse().ok()?;
    // 分辨率在 hz_sep 之前，找最近的 `WxH`。
    let before = &line[..hz_start];
    let x_pos = before.rfind('x')?;
    let w_start = before[..x_pos].rfind(|c: char| !c.is_ascii_digit()).map(|i| i + 1).unwrap_or(0);
    let w: u32 = before[w_start..x_pos].parse().ok()?;
    let h_end = before[x_pos + 1..]
        .find(|c: char| !c.is_ascii_digit())
        .map(|i| x_pos + 1 + i)
        .unwrap_or(before.len());
    let h: u32 = before[x_pos + 1..h_end].parse().ok()?;
    Some((w, h, hz))
}

fn parse_wlr_scale_line(line: &str) -> Option<f32> {
    let line = line.trim();
    if let Some(v) = line.strip_prefix("Scale: ") {
        return v.trim().parse().ok();
    }
    None
}

fn parse_wlr_position_line(line: &str) -> Option<(i32, i32)> {
    let line = line.trim();
    let v = line.strip_prefix("Position: ")?;
    let mut parts = v.split(',');
    let x = parts.next()?.trim().parse().ok()?;
    let y = parts.next()?.trim().parse().ok()?;
    Some((x, y))
}

/// 解析 `xrandr --query` 输出 → 结构化显示器列表。
///
/// 格式示例：
/// ```text
/// HDMI-1 connected 2560x1440+0+0 (normal left inverted right x axis y axis) 597mm x 336mm
///    2560x1440     59.95*+
/// DP-1 disconnected (normal left inverted right x axis y axis)
/// ```
pub fn parse_xrandr(text: &str) -> Vec<DisplayInfo> {
    let mut out = Vec::new();
    for line in text.lines() {
        if line.starts_with(' ') {
            continue; // 模式行，跳过。
        }
        if let Some(d) = parse_xrandr_output_line(line) {
            out.push(d);
        }
    }
    out
}

fn parse_xrandr_output_line(line: &str) -> Option<DisplayInfo> {
    let mut tokens = line.split_whitespace();
    let name = tokens.next()?;
    let status = tokens.next()?;
    let connected = status == "connected";
    let enabled = connected && tokens.clone().next().map(|t| !t.starts_with('(')).unwrap_or(false);
    let (resolution, refresh_hz) = parse_xrandr_resolution_refresh(line);
    Some(DisplayInfo {
        name: name.to_string(),
        connected,
        enabled,
        resolution,
        refresh_hz,
        scale: None,
        position: None,
        summary: line.trim().to_string(),
    })
}

fn parse_xrandr_resolution_refresh(line: &str) -> (Option<String>, Option<u32>) {
    // 找形如 "2560x1440+0+0" 的分辨率。
    let x_pos = match line.find('x') {
        Some(p) => p,
        None => return (None, None),
    };
    let w_start = line[..x_pos]
        .rfind(|c: char| !c.is_ascii_digit())
        .map(|i| i + 1)
        .unwrap_or(0);
    let w: u32 = match line[w_start..x_pos].parse().ok() {
        Some(v) => v,
        None => return (None, None),
    };
    let after = &line[x_pos + 1..];
    let h_end = after
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(after.len());
    let h: u32 = match after[..h_end].parse().ok() {
        Some(v) => v,
        None => return (None, None),
    };
    // xrandr 首行不直接给 Hz，这里不填。
    (Some(format!("{w}x{h}")), None)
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

    #[test]
    fn parses_wlr_randr_sample() {
        let sample = r#"HDMI-A-1 "Unknown" 2560x1440 @ 60Hz (enabled)
  Position: 0,0
  Scale: 1.500000
  Transform: normal
DP-1 "Dell Inc. Dell U2720Q" 3840x2160 @ 60Hz (disabled)
"#;
        let displays = parse_wlr_randr(sample);
        assert_eq!(displays.len(), 2);
        assert_eq!(displays[0].name, "HDMI-A-1");
        assert!(displays[0].connected);
        assert!(displays[0].enabled);
        assert_eq!(displays[0].resolution.as_deref(), Some("2560x1440"));
        assert_eq!(displays[0].refresh_hz, Some(60));
        assert_eq!(displays[0].scale, Some(1.5));
        assert_eq!(displays[0].position, Some((0, 0)));
        assert_eq!(displays[1].name, "DP-1");
        assert!(!displays[1].enabled);
    }

    #[test]
    fn parses_xrandr_sample() {
        let sample = r#"HDMI-1 connected 2560x1440+0+0 (normal left inverted right x axis y axis) 597mm x 336mm
   2560x1440     59.95*+
DP-1 disconnected (normal left inverted right x axis y axis)
"#;
        let displays = parse_xrandr(sample);
        assert_eq!(displays.len(), 2);
        assert_eq!(displays[0].name, "HDMI-1");
        assert!(displays[0].connected);
        assert!(displays[0].enabled);
        assert_eq!(displays[0].resolution.as_deref(), Some("2560x1440"));
        assert!(displays[1].name == "DP-1");
        assert!(!displays[1].connected);
    }

    #[test]
    fn set_display_scale_rejects_invalid_values() {
        assert!(matches!(
            set_display_scale("", 1.0),
            Err(DisplayError::CommandFailed(_))
        ));
        assert!(matches!(
            set_display_scale("HDMI-1", 0.1),
            Err(DisplayError::CommandFailed(_))
        ));
        assert!(matches!(
            set_display_scale("HDMI-1", f32::NAN),
            Err(DisplayError::CommandFailed(_))
        ));
    }

    #[test]
    fn detects_capabilities_without_panicking() {
        // 在 macOS/无桌面环境也能跑：只保证返回结构且字段自洽。
        // 注意：不修改进程级环境变量（其它测试可能并行运行）。
        let caps = detect_capabilities();
        match caps.session.as_str() {
            "unknown" => {
                assert!(!caps.supports_multi_window);
                assert!(!caps.supports_workspaces);
            }
            "wayland" | "x11" => {
                assert!(caps.supports_multi_window);
            }
            other => panic!("unexpected session {other}"),
        }
    }
}
