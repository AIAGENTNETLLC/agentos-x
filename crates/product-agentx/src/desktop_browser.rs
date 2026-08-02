//! 用户可见桌面浏览器启动（给人开窗，不是 agent headless CDP）。
//!
//! # 产品语义
//! - `chrome.*` / `browser.*`：agent 无头自动化（CDP · 需真实 Chromium）
//! - `desktop.open_browser`：给人打开 agentos-browser / epiphany / firefox 等
//!
//! # DISPLAY
//! daemon 常以 systemd 无 DISPLAY 运行。从登录用户 session（/run/user/*/、
//! gdm Xauthority、loginctl）继承显示环境后再 spawn。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub struct OpenBrowserInfo {
    pub launcher: String,
    pub pid: u32,
    pub display: String,
}

/// 打开用户桌面浏览器到 `url`。
pub fn open_user_browser(url: &str) -> Result<OpenBrowserInfo, String> {
    let session = detect_user_session()?;
    let launcher = find_desktop_browser_launcher()?;

    let mut cmd = Command::new(&launcher);
    cmd.arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    if let Some(ref d) = session.display {
        cmd.env("DISPLAY", d);
    }
    if let Some(ref w) = session.wayland_display {
        cmd.env("WAYLAND_DISPLAY", w);
    }
    if let Some(ref xa) = session.xauthority {
        cmd.env("XAUTHORITY", xa);
    }
    if let Some(ref runtime) = session.xdg_runtime_dir {
        cmd.env("XDG_RUNTIME_DIR", runtime);
    }
    if let Some(ref db) = session.dbus_session_bus_address {
        cmd.env("DBUS_SESSION_BUS_ADDRESS", db);
    }
    // 用户可见浏览默认走 GPU 路径（AGENTOS_WEBKIT_ALLOW_GPU=1）。
    // 工厂 greeter/首次白屏缓解仍默认 soft-GL；交互开窗若强制 llvmpipe 会长期 50–70% CPU 风扇狂转。
    // 若白屏再 export AGENTOS_WEBKIT_FORCE_LLVMPIPE=1 回退。
    if std::env::var("AGENTOS_WEBKIT_FORCE_LLVMPIPE").ok().as_deref() != Some("1") {
        cmd.env("AGENTOS_WEBKIT_ALLOW_GPU", "1");
        cmd.env_remove("LIBGL_ALWAYS_SOFTWARE");
        cmd.env_remove("GALLIUM_DRIVER");
        cmd.env_remove("GSK_RENDERER");
        cmd.env_remove("MESA_LOADER_DRIVER_OVERRIDE");
        cmd.env_remove("AGENTOS_WEBKIT_SW_PATH");
    }

    // 脱离 daemon：setsid 风格
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                // 新 session，避免随 daemon 被信号牵连
                libc::setsid();
                Ok(())
            });
        }
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("spawn {} 失败: {e}", launcher.display()))?;

    Ok(OpenBrowserInfo {
        launcher: launcher.display().to_string(),
        pid: child.id(),
        display: session
            .display
            .or(session.wayland_display)
            .unwrap_or_else(|| "(none)".into()),
    })
}

struct UserSessionEnv {
    display: Option<String>,
    wayland_display: Option<String>,
    xauthority: Option<String>,
    xdg_runtime_dir: Option<String>,
    dbus_session_bus_address: Option<String>,
}

fn detect_user_session() -> Result<UserSessionEnv, String> {
    // 1) 进程环境（若已在图形 session 下）
    let mut env = UserSessionEnv {
        display: std::env::var("DISPLAY").ok().filter(|s| !s.is_empty()),
        wayland_display: std::env::var("WAYLAND_DISPLAY").ok().filter(|s| !s.is_empty()),
        xauthority: std::env::var("XAUTHORITY").ok().filter(|s| !s.is_empty()),
        xdg_runtime_dir: std::env::var("XDG_RUNTIME_DIR").ok().filter(|s| !s.is_empty()),
        dbus_session_bus_address: std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .ok()
            .filter(|s| !s.is_empty()),
    };
    if env.display.is_some() || env.wayland_display.is_some() {
        return Ok(env);
    }

    // 2) /run/user/* 常见图形 session
    if let Ok(entries) = std::fs::read_dir("/run/user") {
        let mut uids: Vec<u32> = entries
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter(|u| *u >= 1000)
            .collect();
        uids.sort_unstable();
        for uid in uids.into_iter().rev() {
            let runtime = PathBuf::from(format!("/run/user/{uid}"));
            if !runtime.is_dir() {
                continue;
            }
            // gdm Xauthority
            let xa_gdm = runtime.join("gdm/Xauthority");
            let xa = if xa_gdm.exists() {
                Some(xa_gdm)
            } else {
                let xa2 = runtime.join(".Xauthority");
                if xa2.exists() {
                    Some(xa2)
                } else {
                    None
                }
            };
            // 从 gnome-shell / Xorg 进程 environ 抽 DISPLAY
            if let Some(from_proc) = probe_display_from_user_procs(uid) {
                env.display = from_proc.display.or(env.display);
                env.wayland_display = from_proc.wayland_display.or(env.wayland_display);
                env.xauthority = from_proc
                    .xauthority
                    .or_else(|| xa.as_ref().map(|p| p.display().to_string()));
                env.xdg_runtime_dir = Some(runtime.display().to_string());
                env.dbus_session_bus_address = from_proc
                    .dbus_session_bus_address
                    .or_else(|| {
                        let bus = runtime.join("bus");
                        if bus.exists() {
                            Some(format!("unix:path={}", bus.display()))
                        } else {
                            None
                        }
                    });
                if env.display.is_some() || env.wayland_display.is_some() {
                    return Ok(env);
                }
            }
            // 兜底：:0 / :1 常见
            for d in [":1", ":0"] {
                let sock = PathBuf::from(format!("/tmp/.X11-unix/X{}", &d[1..]));
                if sock.exists() {
                    env.display = Some(d.to_string());
                    env.xauthority = xa.as_ref().map(|p| p.display().to_string());
                    env.xdg_runtime_dir = Some(runtime.display().to_string());
                    let bus = runtime.join("bus");
                    if bus.exists() {
                        env.dbus_session_bus_address =
                            Some(format!("unix:path={}", bus.display()));
                    }
                    return Ok(env);
                }
            }
        }
    }

    Err(
        "无法探测图形会话 DISPLAY（daemon 无图形环境且 /run/user 无登录 seat）。\
         请确认用户已登录桌面，或在 unit 里设置 DISPLAY/XAUTHORITY。"
            .into(),
    )
}

fn probe_display_from_user_procs(uid: u32) -> Option<UserSessionEnv> {
    let proc = Path::new("/proc");
    let Ok(rd) = std::fs::read_dir(proc) else {
        return None;
    };
    for ent in rd.flatten() {
        let name = ent.file_name();
        let pid: u32 = match name.to_str().and_then(|s| s.parse().ok()) {
            Some(p) => p,
            None => continue,
        };
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        let proc_uid = status
            .lines()
            .find(|l| l.starts_with("Uid:"))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u32>().ok())?;
        if proc_uid != uid {
            continue;
        }
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .unwrap_or_default()
            .trim()
            .to_string();
        // 优先图形会话相关进程
        if !(comm.contains("gnome-shell")
            || comm.contains("Xorg")
            || comm.contains("gnome-session")
            || comm == "gdm-x-session"
            || comm.contains("wayland"))
        {
            continue;
        }
        let environ = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
        let mut env = UserSessionEnv {
            display: None,
            wayland_display: None,
            xauthority: None,
            xdg_runtime_dir: None,
            dbus_session_bus_address: None,
        };
        for pair in environ.split(|b| *b == 0) {
            if pair.is_empty() {
                continue;
            }
            let Ok(s) = std::str::from_utf8(pair) else {
                continue;
            };
            if let Some((k, v)) = s.split_once('=') {
                match k {
                    "DISPLAY" if !v.is_empty() => env.display = Some(v.to_string()),
                    "WAYLAND_DISPLAY" if !v.is_empty() => {
                        env.wayland_display = Some(v.to_string())
                    }
                    "XAUTHORITY" if !v.is_empty() => env.xauthority = Some(v.to_string()),
                    "XDG_RUNTIME_DIR" if !v.is_empty() => {
                        env.xdg_runtime_dir = Some(v.to_string())
                    }
                    "DBUS_SESSION_BUS_ADDRESS" if !v.is_empty() => {
                        env.dbus_session_bus_address = Some(v.to_string())
                    }
                    _ => {}
                }
            }
        }
        if env.display.is_some() || env.wayland_display.is_some() {
            return Some(env);
        }
    }
    None
}

fn find_desktop_browser_launcher() -> Result<PathBuf, String> {
    let candidates = [
        "/usr/local/bin/agentos-browser",
        "/usr/local/bin/agentos-browser-launch.sh",
        "/usr/bin/epiphany.real",
        "/usr/bin/epiphany-browser",
        "/usr/bin/epiphany",
        "/usr/bin/firefox",
        "/usr/bin/firefox-esr",
        "/usr/bin/google-chrome-stable",
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/snap/bin/chromium",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if !p.exists() {
            continue;
        }
        // 拒绝 chromium-browser snap stub
        if is_snap_chromium_stub(&p) {
            continue;
        }
        if p.is_file() || p.is_symlink() {
            return Ok(p);
        }
    }
    Err(
        "未找到桌面浏览器启动器（agentos-browser / epiphany / firefox / chrome）。\
         请安装 AgentOS 浏览器或 Firefox。"
            .into(),
    )
}

fn is_snap_chromium_stub(path: &Path) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    if bytes.len() >= 4 && &bytes[0..4] == b"\x7fELF" {
        return false;
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]);
    head.contains("requires the chromium snap") || head.contains("snap install chromium")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_stub_detection() {
        // synthetic: we only test path that doesn't exist isn't stub
        assert!(!is_snap_chromium_stub(Path::new("/nonexistent/chromium")));
    }
}
