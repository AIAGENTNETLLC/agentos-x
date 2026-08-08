//! 本机 Office 信任令牌（local agentx unit ↔ office-suite-api only）。
//!
//! # 安全铁律（kent 2026-08-08）
//! - **不烤进 ISO**、不公网下发可复用 secret
//! - **禁止**落在 agentx 用户可读路径（`$AGENTX_HOME` / home）——SSH 同用户登录可读 0600 文件
//! - 生产落点：`/etc/agentx/office_local_trust.token` + `.env` → **root:root 0400**
//! - 生成：**仅 root**；systemd 用 `EnvironmentFile=-/etc/agentx/office_local_trust.env`
//!   （PID1 以 root 读入后注入 unit 进程 env，User=agentx **读不了文件**）
//! - 进程内：只信 env / systemd credentials；非 root 不落盘生成

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// 历史/测试用文件名（禁止作为生产默认路径）。
pub const OFFICE_LOCAL_TRUST_FILENAME: &str = "office_local_trust.token";

/// 生产 token 明文文件（root:root 0400）。
pub const OFFICE_LOCAL_TRUST_PATH: &str = "/etc/agentx/office_local_trust.token";

/// 生产 EnvironmentFile（root:root 0400）供 systemd 注入 unit。
pub const OFFICE_LOCAL_TRUST_ENV_PATH: &str = "/etc/agentx/office_local_trust.env";

/// 解析 AGENTX_HOME（测试/兼容；**不**用于生产 trust 落盘）。
pub fn agentx_home() -> PathBuf {
    std::env::var("AGENTX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::var("HOME")
                .map(|h| PathBuf::from(h).join(".agentx"))
                .unwrap_or_else(|_| PathBuf::from("/opt/agentx"))
        })
}

/// 生产默认路径（root-only）。
pub fn default_trust_token_path() -> PathBuf {
    if let Ok(p) = std::env::var("OFFICE_LOCAL_TRUST_PATH") {
        let p = p.trim();
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    // 仅测试：显式允许用户目录（默认关）
    if std::env::var("OFFICE_TRUST_ALLOW_USER_HOME").ok().as_deref() == Some("1") {
        return agentx_home().join(OFFICE_LOCAL_TRUST_FILENAME);
    }
    PathBuf::from(OFFICE_LOCAL_TRUST_PATH)
}

fn is_root() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: euid 只读
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// 加载或（仅 root）本机首启生成信任令牌。
///
/// 优先级：
/// 1. env `OFFICE_LOCAL_TRUST_TOKEN`（systemd 已注入 → SSH 进程通常没有）
/// 2. systemd `CREDENTIALS_DIRECTORY` 下的 credential 文件
/// 3. root-only 文件 `/etc/agentx/office_local_trust.token`（若当前进程可读）
/// 4. **仅 root**：生成并写 token + EnvironmentFile 0400
/// 5. 非 root 且无 env：Err（fail-closed，禁止落到 agentx 可读 home）
pub fn load_or_generate_local_trust_token() -> std::io::Result<String> {
    if let Ok(t) = std::env::var("OFFICE_LOCAL_TRUST_TOKEN") {
        let t = t.trim().to_string();
        if !t.is_empty() {
            return Ok(t);
        }
    }
    if let Some(t) = load_from_systemd_credentials() {
        return Ok(t);
    }
    let path = default_trust_token_path();
    // Try read root file (only succeeds for root or if misconfigured 0644)
    if path.is_file() {
        if let Ok(t) = read_token_file(&path) {
            return Ok(t);
        }
        // EACCES as agentx: expected — do not fall back to home
        if !is_root() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "office local trust not in env and /etc/agentx token not readable \
                 (SSH/user shells must not read root-only trust; start via systemd unit)",
            ));
        }
    }
    if !is_root() && std::env::var("OFFICE_TRUST_ALLOW_USER_HOME").ok().as_deref() != Some("1") {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "refuse to generate office local trust as non-root under user-writable path \
             (would be readable by SSH agentx shells)",
        ));
    }
    load_or_generate_local_trust_token_at(&path)
}

fn load_from_systemd_credentials() -> Option<String> {
    let dir = std::env::var("CREDENTIALS_DIRECTORY").ok()?;
    for name in ["office_local_trust", "office-local-trust", "OFFICE_LOCAL_TRUST_TOKEN"] {
        let p = Path::new(&dir).join(name);
        if let Ok(t) = read_token_file(&p) {
            return Some(t);
        }
    }
    None
}

fn read_token_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut s = String::new();
    f.read_to_string(&mut s)?;
    let t = s.trim().to_string();
    // EnvironmentFile form: OFFICE_LOCAL_TRUST_TOKEN=hex...
    if let Some(rest) = t.strip_prefix("OFFICE_LOCAL_TRUST_TOKEN=") {
        let v = rest.trim().to_string();
        if v.len() >= 16 {
            return Ok(v);
        }
    }
    if !t.is_empty() && t.len() >= 16 && !t.contains('=') {
        return Ok(t);
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "trust token file empty or corrupt",
    ))
}

/// 写 token 文件 + EnvironmentFile（调用方应已是 root）。
pub fn load_or_generate_local_trust_token_at(path: &Path) -> std::io::Result<String> {
    if path.is_file() {
        if let Ok(t) = read_token_file(path) {
            let _ = ensure_root_only_permissions(path);
            // keep env file in sync if missing
            let _ = write_env_file_for_systemd(&t);
            return Ok(t);
        }
    }
    let mut raw = [0u8; 32];
    fill_random(&mut raw);
    let token = hex_encode(&raw);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o755));
        }
    }
    {
        let mut f = std::fs::File::create(path)?;
        f.write_all(token.as_bytes())?;
        f.write_all(b"\n")?;
    }
    ensure_root_only_permissions(path)?;
    let _ = write_env_file_for_systemd(&token); // best-effort (needs root for /etc)
    Ok(token)
}

fn write_env_file_for_systemd(token: &str) -> std::io::Result<()> {
    let env_path = if let Ok(p) = std::env::var("OFFICE_LOCAL_TRUST_ENV_PATH") {
        PathBuf::from(p)
    } else if is_root() {
        PathBuf::from(OFFICE_LOCAL_TRUST_ENV_PATH)
    } else {
        // Non-root tests: skip /etc write
        return Ok(());
    };
    if env_path.starts_with("/etc/agentx") || std::env::var("OFFICE_LOCAL_TRUST_ENV_PATH").is_ok() {
        if let Some(parent) = env_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = format!("OFFICE_LOCAL_TRUST_TOKEN={token}\n");
        let mut f = std::fs::File::create(&env_path)?;
        f.write_all(body.as_bytes())?;
        ensure_root_only_permissions(&env_path)?;
    }
    Ok(())
}

/// root:root 0400 — agentx 登录用户不可读。
fn ensure_root_only_permissions(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_mode(0o400);
        std::fs::set_permissions(path, perms)?;
        // chown root:root when possible
        if is_root() {
            if let Some(s) = path.to_str() {
                if let Ok(c) = std::ffi::CString::new(s) {
                    // SAFETY: chown after create as root; path is local filesystem
                    unsafe {
                        let _ = libc::chown(c.as_ptr(), 0, 0);
                    }
                }
            }
        }
    }
    let _ = path;
    Ok(())
}

/// Ensure process env has the token (unit processes after EnvironmentFile, or root generators).
pub fn ensure_local_trust_token_in_env() -> std::io::Result<String> {
    let t = load_or_generate_local_trust_token()?;
    if std::env::var("OFFICE_LOCAL_TRUST_TOKEN")
        .ok()
        .filter(|s| !s.is_empty())
        .is_none()
    {
        std::env::set_var("OFFICE_LOCAL_TRUST_TOKEN", &t);
    }
    Ok(t)
}

fn fill_random(buf: &mut [u8]) {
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
    fn generate_then_stable_at_path() {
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
        std::env::set_var("OFFICE_LOCAL_TRUST_TOKEN", "env-override-token-value-xx");
        let t = load_or_generate_local_trust_token().unwrap();
        assert_eq!(t, "env-override-token-value-xx");
        std::env::remove_var("OFFICE_LOCAL_TRUST_TOKEN");
    }

    #[test]
    fn default_path_is_etc_not_home() {
        std::env::remove_var("OFFICE_TRUST_ALLOW_USER_HOME");
        std::env::remove_var("OFFICE_LOCAL_TRUST_PATH");
        let p = default_trust_token_path();
        assert!(
            p.starts_with("/etc/agentx") || p == PathBuf::from(OFFICE_LOCAL_TRUST_PATH),
            "got {p:?}"
        );
    }
}
