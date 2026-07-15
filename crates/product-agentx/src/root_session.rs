//! 树根 SESSION_DEVICE 客户端（对齐 IM RootIdentityClient + SESSION_DEVICE.md）。
//!
//! 首登：operator RS256 Bearer → POST /api/v1/device → device_credential 落盘  
//! 日常：POST /api/v1/session → access_token（短 JWT）

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// 设备/会话根身份 API 基址（`/api/v1/device` `/api/v1/session` 挂在 api 出口，不经 www 营销站）。
pub const DEFAULT_ROOT_IDENTITY_BASE: &str = "https://api.agentnet.ink";

#[derive(Debug, thiserror::Error)]
pub enum RootSessionError {
    #[error("network: {0}")]
    Network(String),
    #[error("http {status}: {body}")]
    Http { status: u16, body: String },
    #[error("no device credential on disk")]
    NoDeviceCredential,
    #[error("io: {0}")]
    Io(String),
    #[error("decode: {0}")]
    Decode(String),
}

fn root_base() -> String {
    std::env::var("AGENTX_ROOT_IDENTITY_BASE")
        .or_else(|_| std::env::var("ROOT_IDENTITY_BASE_URL"))
        .unwrap_or_else(|_| DEFAULT_ROOT_IDENTITY_BASE.to_string())
        .trim_end_matches('/')
        .to_string()
}

fn device_store_path(home: &Path) -> PathBuf {
    home.join("device_credential.json")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceCredentialPair {
    pub device_id: String,
    pub device_credential: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_principal_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct DeviceRegisterRequest {
    device_id: String,
    platform: String,
    device_name: String,
}

#[derive(Debug, Deserialize)]
struct DeviceRegisterResponse {
    device_id: String,
    device_credential: String,
    #[serde(default)]
    expires_at: Option<String>,
}

#[derive(Debug, Serialize)]
struct SessionExchangeRequest {
    device_id: String,
    device_credential: String,
    source_product: String,
}

#[derive(Debug, Deserialize)]
struct SessionExchangeResponse {
    access_token: String,
    #[serde(default)]
    token_type: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    session_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SessionAccess {
    pub access_token: String,
    pub expires_in: u64,
    pub session_id: Option<String>,
}

pub fn load_device_pair(home: &Path) -> Option<DeviceCredentialPair> {
    let p = device_store_path(home);
    let data = fs::read_to_string(p).ok()?;
    serde_json::from_str(&data).ok()
}

pub fn save_device_pair(home: &Path, pair: &DeviceCredentialPair) -> Result<(), RootSessionError> {
    fs::create_dir_all(home).map_err(|e| RootSessionError::Io(e.to_string()))?;
    let path = device_store_path(home);
    let tmp = home.join("device_credential.json.tmp");
    let json = serde_json::to_string_pretty(pair).map_err(|e| RootSessionError::Decode(e.to_string()))?;
    {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| RootSessionError::Io(e.to_string()))?;
        f.write_all(json.as_bytes())
            .map_err(|e| RootSessionError::Io(e.to_string()))?;
        f.sync_all()
            .map_err(|e| RootSessionError::Io(e.to_string()))?;
    }
    fs::rename(&tmp, &path).map_err(|e| RootSessionError::Io(e.to_string()))?;
    Ok(())
}

pub fn clear_device_pair(home: &Path) {
    let _ = fs::remove_file(device_store_path(home));
}

fn client() -> Result<reqwest::blocking::Client, RootSessionError> {
    reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| RootSessionError::Network(e.to_string()))
}

/// 用 operator/OIDC Bearer 注册设备（同 device_id 轮换 credential）。
pub fn register_device(
    home: &Path,
    oidc_bearer: &str,
    owner_principal_id: Option<&str>,
    platform: &str,
) -> Result<DeviceCredentialPair, RootSessionError> {
    let device_id = load_device_pair(home)
        .map(|p| p.device_id)
        .unwrap_or_else(|| Uuid::new_v4().to_string().to_lowercase());
    let device_name = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("HOST"))
        .unwrap_or_else(|_| "agentos-x".into());
    let body = DeviceRegisterRequest {
        device_id: device_id.clone(),
        platform: platform.to_string(),
        device_name,
    };
    let url = format!("{}/api/v1/device", root_base());
    let resp = client()?
        .post(&url)
        .bearer_auth(oidc_bearer)
        .json(&body)
        .send()
        .map_err(|e| RootSessionError::Network(e.to_string()))?;
    let status = resp.status().as_u16();
    let text = resp
        .text()
        .map_err(|e| RootSessionError::Network(e.to_string()))?;
    if !(200..300).contains(&status) {
        return Err(RootSessionError::Http {
            status,
            body: text.chars().take(400).collect(),
        });
    }
    let parsed: DeviceRegisterResponse =
        serde_json::from_str(&text).map_err(|e| RootSessionError::Decode(e.to_string()))?;
    let pair = DeviceCredentialPair {
        device_id: parsed.device_id,
        device_credential: parsed.device_credential,
        owner_principal_id: owner_principal_id.map(|s| s.to_string()),
    };
    save_device_pair(home, &pair)?;
    Ok(pair)
}

/// device credential → session access JWT。
pub fn exchange_session(
    home: &Path,
    source_product: &str,
) -> Result<SessionAccess, RootSessionError> {
    let pair = load_device_pair(home).ok_or(RootSessionError::NoDeviceCredential)?;
    let body = SessionExchangeRequest {
        device_id: pair.device_id,
        device_credential: pair.device_credential,
        source_product: source_product.to_string(),
    };
    let url = format!("{}/api/v1/session", root_base());
    let resp = client()?
        .post(&url)
        .json(&body)
        .send()
        .map_err(|e| RootSessionError::Network(e.to_string()))?;
    let status = resp.status().as_u16();
    let text = resp
        .text()
        .map_err(|e| RootSessionError::Network(e.to_string()))?;
    if status == 401 {
        clear_device_pair(home);
        return Err(RootSessionError::Http {
            status,
            body: text.chars().take(200).collect(),
        });
    }
    if !(200..300).contains(&status) {
        return Err(RootSessionError::Http {
            status,
            body: text.chars().take(400).collect(),
        });
    }
    let parsed: SessionExchangeResponse =
        serde_json::from_str(&text).map_err(|e| RootSessionError::Decode(e.to_string()))?;
    Ok(SessionAccess {
        access_token: parsed.access_token,
        expires_in: parsed.expires_in.unwrap_or(3600),
        session_id: parsed.session_id,
    })
}

/// 登录后建立/刷新树根 session（best-effort：树根不可达不破 IM 登录）。
///
/// 返回 Some(access_token) 若续期成功。
pub fn establish_root_session_after_login(
    home: &Path,
    operator_bearer: Option<&str>,
    owner_principal_id: Option<&str>,
    platform: &str,
    source_product: &str,
) -> Option<String> {
    // ① 已有 device → 直接 exchange
    if load_device_pair(home).is_some() {
        if let Ok(access) = exchange_session(home, source_product) {
            return Some(access.access_token);
        }
        // 失败则清槽，下面尝试重注册
        clear_device_pair(home);
    }
    // ② 用 operator 票注册 device 再 exchange
    let bearer = operator_bearer.filter(|s| !s.is_empty())?;
    if register_device(home, bearer, owner_principal_id, platform).is_err() {
        return None;
    }
    exchange_session(home, source_product)
        .ok()
        .map(|a| a.access_token)
}

/// 静默续期（CLI/API 启动或 whoami 前可调）。
pub fn silent_renew(home: &Path, source_product: &str) -> Result<SessionAccess, RootSessionError> {
    exchange_session(home, source_product)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn device_pair_roundtrip() {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("ax-root-sess-{n}"));
        let _ = fs::create_dir_all(&home);
        let pair = DeviceCredentialPair {
            device_id: "dev-1".into(),
            device_credential: "cred-secret".into(),
            owner_principal_id: Some("human:x".into()),
        };
        save_device_pair(&home, &pair).unwrap();
        let loaded = load_device_pair(&home).unwrap();
        assert_eq!(loaded.device_credential, "cred-secret");
        clear_device_pair(&home);
        assert!(load_device_pair(&home).is_none());
        let _ = fs::remove_dir_all(&home);
    }
}
