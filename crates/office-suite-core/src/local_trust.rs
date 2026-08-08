//! 本机 Office 信任令牌（local agent ↔ office-suite-api）。
//!
//! - **不烤进 ISO**、不从公网下发可复用 secret
//! - **每机首启**生成一次，写 `$AGENTX_HOME/office_local_trust.token`（0600）
//! - env `OFFICE_LOCAL_TRUST_TOKEN` 优先（运维覆盖 / 测试）

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// 相对 AGENTX_HOME 的文件名。
pub const OFFICE_LOCAL_TRUST_FILENAME: &str = "office_local_trust.token";

/// 解析 AGENTX_HOME（与 human_session / office-suite-api 一致）。
pub fn agentx_home() -> PathBuf {
    std::env::var("AGENTX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::var("HOME")
                .map(|h| PathBuf::from(h).join(".agentx"))
                .unwrap_or_else(|_| PathBuf::from("/opt/agentx"))
        })
}

pub fn default_trust_token_path() -> PathBuf {
    agentx_home().join(OFFICE_LOCAL_TRUST_FILENAME)
}

/// 加载或本机首启生成信任令牌（返回明文 token 字符串，hex）。
///
/// 优先级：
/// 1. env `OFFICE_LOCAL_TRUST_TOKEN`（非空）
/// 2. 文件 `$AGENTX_HOME/office_local_trust.token`
/// 3. 生成 32 字节随机 → hex 写入 0600 → 返回
pub fn load_or_generate_local_trust_token() -> std::io::Result<String> {
    if let Ok(t) = std::env::var("OFFICE_LOCAL_TRUST_TOKEN") {
        let t = t.trim().to_string();
        if !t.is_empty() {
            return Ok(t);
        }
    }
    load_or_generate_local_trust_token_at(&default_trust_token_path())
}

pub fn load_or_generate_local_trust_token_at(path: &Path) -> std::io::Result<String> {
    if path.is_file() {
        let mut f = std::fs::File::open(path)?;
        let mut s = String::new();
        f.read_to_string(&mut s)?;
        let t = s.trim().to_string();
        if !t.is_empty() && t.len() >= 16 {
            let _ = ensure_token_permissions(path);
            return Ok(t);
        }
        // corrupt / too short → regenerate
    }
    let mut raw = [0u8; 32];
    fill_random(&mut raw);
    let token = hex_encode(&raw);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    {
        let mut f = std::fs::File::create(path)?;
        f.write_all(token.as_bytes())?;
        f.write_all(b"\n")?;
    }
    ensure_token_permissions(path)?;
    Ok(token)
}

/// Ensure process env has the token (for child processes / header senders).
pub fn ensure_local_trust_token_in_env() -> std::io::Result<String> {
    let t = load_or_generate_local_trust_token()?;
    if std::env::var("OFFICE_LOCAL_TRUST_TOKEN")
        .ok()
        .filter(|s| !s.is_empty())
        .is_none()
    {
        // SAFETY: process-local env for same-host agent/office coupling only.
        std::env::set_var("OFFICE_LOCAL_TRUST_TOKEN", &t);
    }
    Ok(t)
}

fn ensure_token_permissions(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_mode(0o600);
        std::fs::set_permissions(path, perms)?;
        // Prefer owner agentx if running as root
        if let Ok(meta) = std::fs::metadata(path) {
            let _ = meta;
        }
    }
    let _ = path;
    Ok(())
}

fn fill_random(buf: &mut [u8]) {
    // Prefer getrandom if available via std on modern rustc we use loop
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "android"))]
    {
        use std::fs::File;
        if let Ok(mut f) = File::open("/dev/urandom") {
            if f.read_exact(buf).is_ok() {
                return;
            }
        }
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let seed = now.as_nanos() as u64
        ^ (std::process::id() as u64).wrapping_mul(0x9E3779B97F4A7C15);
    for (i, b) in buf.iter_mut().enumerate() {
        let v = seed
            .wrapping_mul(0x100000001B3)
            .wrapping_add(i as u64)
            .wrapping_mul(0xC6A4A7935BD1E995);
        *b = (v >> ((i % 8) * 8)) as u8;
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xf) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_then_stable() {
        let dir = std::env::temp_dir().join(format!(
            "office-local-trust-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(OFFICE_LOCAL_TRUST_FILENAME);
        let t1 = load_or_generate_local_trust_token_at(&path).unwrap();
        let t2 = load_or_generate_local_trust_token_at(&path).unwrap();
        assert_eq!(t1, t2);
        assert!(t1.len() >= 32);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn env_overrides_file() {
        let dir = std::env::temp_dir().join(format!(
            "office-local-trust-env-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(OFFICE_LOCAL_TRUST_FILENAME);
        let _ = load_or_generate_local_trust_token_at(&path).unwrap();
        // env path is tested via set_var carefully
        std::env::set_var("OFFICE_LOCAL_TRUST_TOKEN", "env-override-token-value-xx");
        let t = load_or_generate_local_trust_token().unwrap();
        assert_eq!(t, "env-override-token-value-xx");
        std::env::remove_var("OFFICE_LOCAL_TRUST_TOKEN");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
