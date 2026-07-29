//! Public CDN runtime OTA index — `OTA_RELEASE_SIGN` / product `latest.json`.
//!
//! URL: `{AGENTOS_OTA_BASE_URL}/{product}/{channel}/latest.json`
//! Default base: `https://downloads.aiagentnet.cloud/ota`
//! Default product/channel: `agentx-runtime` / `stable`
//!
//! This is the **product** channel the System Update panel must use.
//! Distinct from the extended A/B [`ChannelManifest`] (edition path layout).

use std::path::{Path, PathBuf};

use base64::Engine as _;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{UpdateError, UpdateErrorCode};

/// Default public OTA root (artifacts + latest.json).
pub const DEFAULT_OTA_BASE_URL: &str = "https://downloads.aiagentnet.cloud/ota";
pub const DEFAULT_PRODUCT: &str = "agentx-runtime";
pub const DEFAULT_CHANNEL: &str = "stable";
pub const DEFAULT_PUBKEYS_PATH: &str = "/etc/agentx/ota/pubkeys.ed25519";

/// Config for the public runtime OTA channel (env-overridable).
#[derive(Debug, Clone)]
pub struct RuntimeOtaConfig {
    pub base_url: String,
    pub product: String,
    pub channel: String,
    pub pubkeys_path: PathBuf,
}

impl RuntimeOtaConfig {
    pub fn from_env() -> Self {
        let base = std::env::var("AGENTOS_OTA_BASE_URL")
            .or_else(|_| std::env::var("AGENTX_OTA_BASE_URL"))
            .unwrap_or_else(|_| DEFAULT_OTA_BASE_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        let product =
            std::env::var("AGENTOS_OTA_PRODUCT").unwrap_or_else(|_| DEFAULT_PRODUCT.to_string());
        let channel =
            std::env::var("AGENTOS_OTA_CHANNEL").unwrap_or_else(|_| DEFAULT_CHANNEL.to_string());
        let pubkeys = std::env::var("AGENTOS_OTA_PUBKEYS")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(DEFAULT_PUBKEYS_PATH));
        Self {
            base_url: base,
            product,
            channel,
            pubkeys_path: pubkeys,
        }
    }

    pub fn latest_index_url(&self) -> String {
        format!(
            "{}/{}/{}/latest.json",
            self.base_url.trim_end_matches('/'),
            self.product,
            self.channel
        )
    }
}

/// Public `latest.json` (OTA_RELEASE_SIGN 7 fields + signature + optional status).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeReleaseIndex {
    pub product: String,
    pub channel: String,
    /// When channel is withdrawn, may be null / missing.
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub build: Option<u64>,
    #[serde(default)]
    pub artifact_sha256: Option<String>,
    #[serde(default)]
    pub artifact_size: Option<u64>,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub alg: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    /// Explicit withdrawal (kent 2026-07-29): no consumable OTA.
    #[serde(default)]
    pub status: Option<String>,
}

impl RuntimeReleaseIndex {
    pub fn is_withdrawn(&self) -> bool {
        self.status
            .as_deref()
            .map(|s| s.eq_ignore_ascii_case("withdrawn"))
            .unwrap_or(false)
    }

    /// Fully usable release with all fields required for download+verify.
    pub fn as_usable(&self) -> Result<UsableRelease, UpdateError> {
        if self.is_withdrawn() {
            return Err(UpdateError::new(
                UpdateErrorCode::Unknown,
                "OTA channel withdrawn — no public runtime package (await ISO / re-publish)",
            ));
        }
        let version = self
            .version
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                UpdateError::new(
                    UpdateErrorCode::Unknown,
                    "latest.json has no version (channel empty or withdrawn)",
                )
            })?
            .to_string();
        let build = self.build.ok_or_else(|| {
            UpdateError::new(UpdateErrorCode::Unknown, "latest.json missing build")
        })?;
        let artifact_sha256 = self
            .artifact_sha256
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                UpdateError::new(
                    UpdateErrorCode::Unknown,
                    "latest.json missing artifact_sha256",
                )
            })?
            .to_string();
        let artifact_size = self.artifact_size.unwrap_or(0);
        let download_url = self
            .download_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                UpdateError::new(UpdateErrorCode::Unknown, "latest.json missing download_url")
            })?
            .to_string();
        let signature = self
            .signature
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                UpdateError::new(
                    UpdateErrorCode::ChannelManifestSignatureInvalid,
                    "latest.json missing signature (unsigned refused)",
                )
            })?
            .to_string();
        Ok(UsableRelease {
            product: self.product.clone(),
            channel: self.channel.clone(),
            version,
            build,
            artifact_sha256,
            artifact_size,
            download_url,
            signature,
            notes: self.notes.clone(),
        })
    }
}

/// Fully validated release fields for download + apply.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsableRelease {
    pub product: String,
    pub channel: String,
    pub version: String,
    pub build: u64,
    pub artifact_sha256: String,
    pub artifact_size: u64,
    pub download_url: String,
    pub signature: String,
    pub notes: Option<String>,
}

impl UsableRelease {
    /// Canonical bytes for OTA_RELEASE_SIGN Ed25519 (LF, no trailing newline).
    pub fn canonical_bytes(&self) -> Vec<u8> {
        format!(
            "agentos-ota-manifest-v1\n\
product={}\n\
channel={}\n\
version={}\n\
build={}\n\
artifact_sha256={}\n\
artifact_size={}\n\
download_url={}",
            self.product,
            self.channel,
            self.version,
            self.build,
            self.artifact_sha256,
            self.artifact_size,
            self.download_url
        )
        .into_bytes()
    }

    /// Verify Ed25519 signature against any pubkey in the trust file.
    pub fn verify_signature_with_pubkeys_file(&self, path: &Path) -> Result<(), UpdateError> {
        let raw = std::fs::read_to_string(path).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::ChannelManifestSignatureInvalid,
                format!("cannot read pubkeys {}: {e}", path.display()),
            )
        })?;
        let keys = parse_pubkeys_file(&raw)?;
        if keys.is_empty() {
            return Err(UpdateError::new(
                UpdateErrorCode::ChannelManifestSignatureInvalid,
                format!("no pubkeys in {}", path.display()),
            ));
        }
        let sig_bytes = base64::engine::general_purpose::STANDARD
            .decode(self.signature.trim())
            .map_err(|e| {
                UpdateError::new(
                    UpdateErrorCode::ChannelManifestSignatureInvalid,
                    format!("signature base64 decode failed: {e}"),
                )
            })?;
        let sig_arr: [u8; 64] = sig_bytes.as_slice().try_into().map_err(|_| {
            UpdateError::new(
                UpdateErrorCode::ChannelManifestSignatureInvalid,
                format!("signature not 64 bytes: {}", sig_bytes.len()),
            )
        })?;
        let signature = Signature::from_bytes(&sig_arr);
        let msg = self.canonical_bytes();
        for pk in &keys {
            if let Ok(vk) = VerifyingKey::from_bytes(pk) {
                if vk.verify_strict(&msg, &signature).is_ok() {
                    return Ok(());
                }
            }
        }
        Err(UpdateError::new(
            UpdateErrorCode::ChannelManifestSignatureInvalid,
            "Ed25519 signature verification failed against all trusted pubkeys",
        ))
    }

    pub fn verify_artifact_sha256(&self, bytes: &[u8]) -> Result<(), UpdateError> {
        let actual = hex::encode(Sha256::digest(bytes));
        let expected = self
            .artifact_sha256
            .trim()
            .strip_prefix("sha256:")
            .unwrap_or(self.artifact_sha256.trim());
        if actual.eq_ignore_ascii_case(expected) {
            Ok(())
        } else {
            Err(UpdateError::new(
                UpdateErrorCode::DownloadChecksumMismatch,
                format!("artifact sha256 mismatch: expected {expected}, got {actual}"),
            ))
        }
    }
}

fn parse_pubkeys_file(raw: &str) -> Result<Vec<[u8; 32]>, UpdateError> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(line)
            .map_err(|e| {
                UpdateError::new(
                    UpdateErrorCode::ChannelManifestSignatureInvalid,
                    format!("pubkey base64 decode failed: {e}"),
                )
            })?;
        let arr: [u8; 32] = bytes.as_slice().try_into().map_err(|_| {
            UpdateError::new(
                UpdateErrorCode::ChannelManifestSignatureInvalid,
                format!("pubkey not 32 bytes: {}", bytes.len()),
            )
        })?;
        out.push(arr);
    }
    Ok(out)
}

/// HTTP GET latest.json and parse.
pub async fn fetch_runtime_release(
    config: &RuntimeOtaConfig,
) -> Result<RuntimeReleaseIndex, UpdateError> {
    let url = config.latest_index_url();
    let resp = reqwest::get(&url).await.map_err(|e| {
        UpdateError::new(
            UpdateErrorCode::Unknown,
            format!("HTTP GET {url} failed: {e}"),
        )
    })?;
    let status = resp.status();
    if status.as_u16() == 404 {
        return Err(UpdateError::new(
            UpdateErrorCode::Unknown,
            format!("no release index at {url}"),
        ));
    }
    if !status.is_success() {
        return Err(UpdateError::new(
            UpdateErrorCode::Unknown,
            format!("HTTP {status} for {url}"),
        ));
    }
    let body = resp.bytes().await.map_err(|e| {
        UpdateError::new(
            UpdateErrorCode::Unknown,
            format!("failed to read latest.json body: {e}"),
        )
    })?;
    serde_json::from_slice(&body).map_err(|e| {
        UpdateError::new(
            UpdateErrorCode::ChannelManifestSignatureInvalid,
            format!("latest.json parse failed: {e}"),
        )
    })
}

/// Fetch, require usable release, verify signature.
pub async fn fetch_and_verify_usable_release(
    config: &RuntimeOtaConfig,
) -> Result<UsableRelease, UpdateError> {
    let idx = fetch_runtime_release(config).await?;
    let usable = idx.as_usable()?;
    usable.verify_signature_with_pubkeys_file(&config.pubkeys_path)?;
    Ok(usable)
}

/// Download artifact bytes and verify sha256.
pub async fn download_release_artifact(
    release: &UsableRelease,
) -> Result<Vec<u8>, UpdateError> {
    let resp = reqwest::get(&release.download_url).await.map_err(|e| {
        UpdateError::new(
            UpdateErrorCode::DownloadInterrupted,
            format!("download {} failed: {e}", release.download_url),
        )
    })?;
    if !resp.status().is_success() {
        return Err(UpdateError::new(
            UpdateErrorCode::DownloadInterrupted,
            format!(
                "download HTTP {} url={}",
                resp.status(),
                release.download_url
            ),
        ));
    }
    let bytes = resp.bytes().await.map_err(|e| {
        UpdateError::new(
            UpdateErrorCode::DownloadInterrupted,
            format!("read artifact body failed: {e}"),
        )
    })?;
    release.verify_artifact_sha256(&bytes)?;
    Ok(bytes.to_vec())
}

/// Simple semver-ish compare: true if `remote` is newer than `local`.
pub fn version_is_newer(remote: &str, local: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.split(|c: char| !c.is_ascii_digit())
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.parse().ok())
            .collect()
    };
    let a = parse(remote);
    let b = parse(local);
    let len = a.len().max(b.len());
    for i in 0..len {
        let va = a.get(i).copied().unwrap_or(0);
        let vb = b.get(i).copied().unwrap_or(0);
        if va != vb {
            return va > vb;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn withdrawn_not_usable() {
        let idx = RuntimeReleaseIndex {
            product: "agentx-runtime".into(),
            channel: "stable".into(),
            version: None,
            build: None,
            artifact_sha256: None,
            artifact_size: None,
            download_url: None,
            signature: None,
            alg: Some("ed25519".into()),
            notes: Some("withdrawn".into()),
            status: Some("withdrawn".into()),
        };
        assert!(idx.is_withdrawn());
        assert!(idx.as_usable().is_err());
    }

    #[test]
    fn version_compare() {
        assert!(version_is_newer("0.0.6", "0.0.5"));
        assert!(!version_is_newer("0.0.5", "0.0.6"));
        assert!(!version_is_newer("1.0.0", "1.0.0"));
    }

    #[test]
    fn canonical_layout() {
        let u = UsableRelease {
            product: "agentx-runtime".into(),
            channel: "stable".into(),
            version: "0.0.6".into(),
            build: 1,
            artifact_sha256: "aa".repeat(32),
            artifact_size: 10,
            download_url: "https://example/a.tar.gz".into(),
            signature: "sig".into(),
            notes: None,
        };
        let s = String::from_utf8(u.canonical_bytes()).unwrap();
        assert!(s.starts_with("agentos-ota-manifest-v1\n"));
        assert!(!s.ends_with('\n'));
    }
}
