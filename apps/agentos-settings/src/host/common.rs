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
    let path = which(bin).ok_or_else(|| HostError::new(format!("未找到命令：{bin}")))?;
    let output = Command::new(&path)
        .args(args)
        .output()
        .map_err(|e| HostError::new(format!("{bin} 执行失败：{e}")))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let out = String::from_utf8_lossy(&output.stdout);
        let msg = if !err.trim().is_empty() {
            err.trim().to_string()
        } else if !out.trim().is_empty() {
            out.trim().to_string()
        } else {
            format!("{bin} 退出码 {:?}", output.status.code())
        };
        return Err(HostError::new(msg));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Like run_cmd but allow non-zero exit and still return combined output (for parsers that accept status).
pub fn run_cmd_loose(bin: &str, args: &[&str]) -> Result<(i32, String, String), HostError> {
    let path = which(bin).ok_or_else(|| HostError::new(format!("未找到命令：{bin}")))?;
    let output = Command::new(&path)
        .args(args)
        .output()
        .map_err(|e| HostError::new(format!("{bin} 执行失败：{e}")))?;
    let code = output.status.code().unwrap_or(-1);
    Ok((
        code,
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    ))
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
}
