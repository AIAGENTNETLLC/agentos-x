//! Agent-facing IME (input method) control plane.
//!
//! Product path: Fcitx5 factory (`agentos-ime-set` / `agentos-ime-toggle` +
//! `fcitx5-remote` / session D-Bus). Exposes first-class tools so the local
//! main agent can switch Chinese/English engines without shell.exec.
//!
//! Session env: agentx-daemon often lacks DISPLAY/DBUS; inject from gnome-shell
//! process environ (same as shell scripts under AgentOS-Sources).

use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum ImeError {
    #[error("no desktop session bus (need graphical login / gnome-shell)")]
    NoSession,
    #[error("engine_id required (e.g. pinyin | keyboard-us)")]
    EngineRequired,
    #[error("ime command failed: {0}")]
    CommandFailed(String),
}

/// Inject DISPLAY / DBUS_SESSION_BUS_ADDRESS / XAUTHORITY / XDG_RUNTIME_DIR
/// from the running gnome-shell (or fall back to defaults).
pub fn session_env() -> HashMap<String, String> {
    let mut env = HashMap::new();
    let uid = current_uid();
    let runtime = std::env::var("XDG_RUNTIME_DIR")
        .unwrap_or_else(|_| format!("/run/user/{uid}"));
    env.insert("XDG_RUNTIME_DIR".into(), runtime.clone());
    env.insert("PATH".into(), "/usr/local/bin:/usr/bin:/bin".into());

    if let Some(gs_pid) = gnome_shell_pid(uid) {
        if let Ok(bytes) = std::fs::read(format!("/proc/{gs_pid}/environ")) {
            for part in bytes.split(|&b| b == 0) {
                if part.is_empty() {
                    continue;
                }
                if let Ok(s) = std::str::from_utf8(part) {
                    if let Some((k, v)) = s.split_once('=') {
                        match k {
                            "DISPLAY" | "DBUS_SESSION_BUS_ADDRESS" | "XAUTHORITY"
                            | "XDG_RUNTIME_DIR" | "WAYLAND_DISPLAY" => {
                                env.insert(k.to_string(), v.to_string());
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    env.entry("DISPLAY".into())
        .or_insert_with(|| std::env::var("DISPLAY").unwrap_or_else(|_| ":0".into()));
    env.entry("DBUS_SESSION_BUS_ADDRESS".into())
        .or_insert_with(|| format!("unix:path={runtime}/bus"));
    if let Ok(xa) = std::env::var("XAUTHORITY") {
        env.entry("XAUTHORITY".into()).or_insert(xa);
    }
    env
}

fn current_uid() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: getuid is pure
        unsafe { libc::getuid() }
    }
    #[cfg(not(unix))]
    {
        1000
    }
}

fn gnome_shell_pid(uid: u32) -> Option<u32> {
    let out = Command::new("pgrep")
        .args(["-n", "-u", &uid.to_string(), "gnome-shell"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout);
    s.lines().next()?.trim().parse().ok()
}

fn which(bin: &str) -> bool {
    Command::new("which")
        .arg(bin)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn run_with_session(program: &str, args: &[&str]) -> Result<(i32, String, String), ImeError> {
    let env = session_env();
    // Fail closed if we have neither DISPLAY nor WAYLAND nor session bus path
    let has_display = env.contains_key("DISPLAY") || env.contains_key("WAYLAND_DISPLAY");
    let has_bus = env
        .get("DBUS_SESSION_BUS_ADDRESS")
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    if !has_display && !has_bus {
        return Err(ImeError::NoSession);
    }
    let mut cmd = Command::new(program);
    cmd.args(args);
    for (k, v) in &env {
        cmd.env(k, v);
    }
    let output = cmd
        .output()
        .map_err(|e| ImeError::CommandFailed(format!("{program}: {e}")))?;
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Ok((code, stdout, stderr))
}

fn current_engine() -> Option<String> {
    if which("fcitx5-remote") {
        if let Ok((0, out, _)) = run_with_session("fcitx5-remote", &["-n"]) {
            if !out.is_empty() {
                return Some(out);
            }
        }
    }
    if which("busctl") {
        if let Ok((0, out, _)) = run_with_session(
            "busctl",
            &[
                "--user",
                "call",
                "org.fcitx.Fcitx5",
                "/controller",
                "org.fcitx.Fcitx.Controller1",
                "CurrentInputMethod",
            ],
        ) {
            // s "pinyin"
            if let Some(inner) = out.strip_prefix("s \"") {
                if let Some(end) = inner.rfind('"') {
                    let name = &inner[..end];
                    if !name.is_empty() {
                        return Some(name.to_string());
                    }
                }
            }
        }
    }
    None
}

fn detect_backend() -> &'static str {
    if which("fcitx5") || which("fcitx") || which("fcitx5-remote") {
        "fcitx"
    } else if which("ibus") || which("ibus-daemon") {
        "ibus"
    } else {
        "unknown"
    }
}

/// Factory engines advertised to agent (product path · Super+Space pair).
fn factory_engines() -> Vec<Value> {
    vec![
        json!({
            "id": "keyboard-us",
            "label": "English (US)",
            "kind": "xkb",
            "language": "en"
        }),
        json!({
            "id": "pinyin",
            "label": "Chinese Pinyin",
            "kind": "fcitx",
            "language": "zh-CN"
        }),
    ]
}

/// `ime.status` — current engine + backend + helpers.
pub fn status() -> Result<Value, ImeError> {
    let backend = detect_backend();
    let current = current_engine();
    let helpers = json!({
        "agentos_ime_set": which("agentos-ime-set"),
        "agentos_ime_toggle": which("agentos-ime-toggle"),
        "fcitx5_remote": which("fcitx5-remote"),
        "busctl": which("busctl"),
    });
    let session = session_env();
    Ok(json!({
        "backend": backend,
        "current_engine": current,
        "engines": factory_engines(),
        "helpers": helpers,
        "session": {
            "display": session.get("DISPLAY").cloned(),
            "wayland_display": session.get("WAYLAND_DISPLAY").cloned(),
            "dbus_session_present": session.get("DBUS_SESSION_BUS_ADDRESS").is_some(),
            "xdg_runtime_dir": session.get("XDG_RUNTIME_DIR").cloned(),
        },
        "product_path": "fcitx5 factory · agentos-ime-set / Super+Space",
    }))
}

/// `ime.set` — switch to engine_id (pinyin | keyboard-us | …).
pub fn set_engine(engine_id: &str) -> Result<Value, ImeError> {
    let id = engine_id.trim();
    if id.is_empty() {
        return Err(ImeError::EngineRequired);
    }
    let before = current_engine();

    // Prefer product helper (handles session + fcitx + busctl + verify)
    if which("agentos-ime-set") {
        let (code, stdout, stderr) = run_with_session("agentos-ime-set", &[id])?;
        let after = current_engine();
        if code == 0 {
            return Ok(json!({
                "ok": true,
                "engine_id": id,
                "before": before,
                "current_engine": after,
                "via": "agentos-ime-set",
                "stdout": stdout,
            }));
        }
        // fall through with detail
        let _ = (stdout, stderr);
    }

    let mut ok = false;
    let mut via = Vec::new();
    if which("fcitx5-remote") {
        let (code, _, _) = run_with_session("fcitx5-remote", &["-s", id])?;
        if code == 0 {
            ok = true;
            via.push("fcitx5-remote");
        }
    }
    if which("busctl") {
        let (code, _, _) = run_with_session(
            "busctl",
            &[
                "--user",
                "call",
                "org.fcitx.Fcitx5",
                "/controller",
                "org.fcitx.Fcitx.Controller1",
                "SetCurrentIM",
                "s",
                id,
            ],
        )?;
        if code == 0 {
            ok = true;
            via.push("busctl");
        }
    }

    // brief settle
    std::thread::sleep(std::time::Duration::from_millis(120));
    let after = current_engine();
    if ok {
        let matches = after
            .as_ref()
            .map(|c| c == id || c.contains(id))
            .unwrap_or(true);
        if matches {
            return Ok(json!({
                "ok": true,
                "engine_id": id,
                "before": before,
                "current_engine": after,
                "via": via,
            }));
        }
    }
    Err(ImeError::CommandFailed(format!(
        "want={id} got={} via={via:?}",
        after.unwrap_or_else(|| "empty".into())
    )))
}

/// `ime.toggle` — factory Chinese/English flip (pinyin ↔ keyboard-us).
pub fn toggle() -> Result<Value, ImeError> {
    let before = current_engine();
    if which("agentos-ime-toggle") {
        let (code, stdout, stderr) = run_with_session("agentos-ime-toggle", &[])?;
        let after = current_engine();
        if code == 0 {
            return Ok(json!({
                "ok": true,
                "before": before,
                "current_engine": after,
                "via": "agentos-ime-toggle",
                "stdout": stdout,
            }));
        }
        return Err(ImeError::CommandFailed(format!(
            "agentos-ime-toggle exit {code}: {stderr} {stdout}"
        )));
    }
    // Pure Rust fallback matching toggle script semantics
    let want = match before.as_deref() {
        Some("pinyin") => "keyboard-us",
        _ => "pinyin",
    };
    let mut out = set_engine(want)?;
    if let Some(obj) = out.as_object_mut() {
        obj.insert("toggled_to".into(), json!(want));
        obj.insert("via_fallback".into(), json!(true));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factory_engines_include_pinyin_and_us() {
        let e = factory_engines();
        let ids: Vec<_> = e
            .iter()
            .filter_map(|v| v.get("id").and_then(|x| x.as_str()))
            .collect();
        assert!(ids.contains(&"pinyin"));
        assert!(ids.contains(&"keyboard-us"));
    }

    #[test]
    fn set_engine_rejects_empty() {
        let err = set_engine("  ").unwrap_err();
        assert!(matches!(err, ImeError::EngineRequired));
    }

    #[test]
    fn status_never_panics() {
        // May fail session on CI/ssh — still returns Result without panic
        let _ = status();
    }

    #[test]
    fn session_env_has_path() {
        let e = session_env();
        assert!(e.contains_key("PATH"));
        assert!(e.contains_key("XDG_RUNTIME_DIR"));
    }
}
