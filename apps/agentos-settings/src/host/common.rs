//! Shared host helpers (shipped).

use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostError {
    pub message: String,
}

impl HostError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
        }
    }
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

/// Locate executable on PATH (shipped).
pub fn which(bin: &str) -> Option<std::path::PathBuf> {
    if let Ok(p) = std::env::var("PATH") {
        for d in p.split(':') {
            let c = Path::new(d).join(bin);
            if c.is_file() {
                return Some(c);
            }
        }
    }
    // common Linux paths when PATH is minimal
    for d in ["/usr/bin", "/bin", "/usr/sbin", "/sbin", "/usr/local/bin"] {
        let c = Path::new(d).join(bin);
        if c.is_file() {
            return Some(c);
        }
    }
    None
}

/// Run a command; return stdout on success or HostError (shipped path).
pub fn run_cmd(bin: &str, args: &[&str]) -> Result<String, HostError> {
    let path = which(bin).ok_or_else(|| {
        HostError::new(crate::i18n::tr(
            &format!("未找到命令：{bin}"),
            &format!("Command not found: {bin}"),
        ))
    })?;
    let output = Command::new(&path)
        .args(args)
        .output()
        .map_err(|e| {
            HostError::new(crate::i18n::tr(
                &format!("{bin} 执行失败：{e}"),
                &format!("{bin} failed to run: {e}"),
            ))
        })?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let out = String::from_utf8_lossy(&output.stdout);
        let msg = if !err.trim().is_empty() {
            err.trim().to_string()
        } else if !out.trim().is_empty() {
            out.trim().to_string()
        } else {
            crate::i18n::tr(
                &format!("{bin} 退出码 {:?}", output.status.code()),
                &format!("{bin} exit code {:?}", output.status.code()),
            )
        };
        return Err(HostError::new(msg));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Like run_cmd but allow non-zero exit and still return combined output (for parsers that accept status).
pub fn run_cmd_loose(bin: &str, args: &[&str]) -> Result<(i32, String, String), HostError> {
    let path = which(bin).ok_or_else(|| {
        HostError::new(crate::i18n::tr(
            &format!("未找到命令：{bin}"),
            &format!("Command not found: {bin}"),
        ))
    })?;
    let output = Command::new(&path)
        .args(args)
        .output()
        .map_err(|e| {
            HostError::new(crate::i18n::tr(
                &format!("{bin} 执行失败：{e}"),
                &format!("{bin} failed to run: {e}"),
            ))
        })?;
    let code = output.status.code().unwrap_or(-1);
    Ok((
        code,
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    ))
}

/// 需要注入的会话总线地址：已设置 DBUS_SESSION_BUS_ADDRESS 或无用户总线套接字时为 None。
/// dconf 写必须走会话总线（读可直接读库文件）；ssh/裸 env 启动时 env 常缺该变量。
fn session_bus_override() -> Option<String> {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
        return None;
    }
    let uid = run_cmd("id", &["-u"]).ok()?.trim().to_string();
    if uid.is_empty() {
        return None;
    }
    let sock = format!("/run/user/{uid}/bus");
    Path::new(&sock)
        .exists()
        .then(|| format!("unix:path={sock}"))
}

/// gsettings/dconf 写路径专用：确保带会话总线（生产会话内零开销直通）。
pub fn run_cmd_session(bin: &str, args: &[&str]) -> Result<String, HostError> {
    let Some(bus) = session_bus_override() else {
        return run_cmd(bin, args);
    };
    let path = which(bin).ok_or_else(|| {
        HostError::new(crate::i18n::tr(
            &format!("未找到命令：{bin}"),
            &format!("Command not found: {bin}"),
        ))
    })?;
    let output = Command::new(&path)
        .args(args)
        .env("DBUS_SESSION_BUS_ADDRESS", &bus)
        .output()
        .map_err(|e| {
            HostError::new(crate::i18n::tr(
                &format!("{bin} 执行失败：{e}"),
                &format!("{bin} failed to run: {e}"),
            ))
        })?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(HostError::new(err.trim().to_string()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_finds_sh_or_none_honest() {
        // On Unix CI/mac harness, sh almost always exists
        let _ = which("sh");
        // nonsense binary must be None
        assert!(which("agentos-settings-tool-that-does-not-exist-xyz").is_none());
    }

    #[test]
    fn session_cmd_works_with_or_without_bus_env() {
        // id -u 与总线无关：有无 DBUS_SESSION_BUS_ADDRESS 都必须成功（宇 ssh 裸 env 回归）
        let out = run_cmd_session("id", &["-u"]).expect("id -u must run");
        assert!(!out.trim().is_empty());
    }
}
