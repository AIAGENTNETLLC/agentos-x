//! 已装盘用户 OTA 产品链（查源 → 下载 → Ed25519 验签 → 拒降级 → 应用）。
//!
//! 发布源默认：`AGENTOS_OTA_BASE_URL`（例 `https://downloads.aiagentnet.cloud/ota`）
//! 通道索引：`{base}/{product}/{channel}/latest.json`（含 7 字段 manifest + signature）
//! 制品：`download_url` 指向的 tarball（内含 bin/agentx）。
//!
//! 与决策 `DECISION_AgentOS_X_已装盘用户走OTA升级_2026-07-18` 对齐：已装盘只走 OTA。

use crate::ota_verify::{self, OtaManifest, OtaVerifyError, PUBKEYS_PATH};
use crate::upgrade::{OtaUpgradeContext, UpgradeError, UpgradeExecutor, UpgradePlan};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// 默认公网 OTA 根（制品 + latest.json 投影）。
pub const DEFAULT_OTA_BASE_URL: &str = "https://downloads.aiagentnet.cloud/ota";
pub const DEFAULT_PRODUCT: &str = "agentx-runtime";
pub const DEFAULT_CHANNEL: &str = "stable";
/// 底座安全包频道（内核 / tar / ntfs 等 · 与 runtime 并列）。
pub const DEFAULT_BASE_PRODUCT: &str = "agentos-base";
pub const DEFAULT_BASE_CHANNEL: &str = "stable";
pub const BASE_SECURITY_VERSION_REL: &str = "base-security.version";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OtaSourceConfig {
    /// 例 https://downloads.aiagentnet.cloud/ota
    pub base_url: String,
    pub product: String,
    pub channel: String,
    pub pubkeys_path: PathBuf,
}

impl OtaSourceConfig {
    pub fn from_env() -> Self {
        let base = std::env::var("AGENTOS_OTA_BASE_URL")
            .or_else(|_| std::env::var("AGENTX_OTA_BASE_URL"))
            .unwrap_or_else(|_| DEFAULT_OTA_BASE_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        let product = std::env::var("AGENTOS_OTA_PRODUCT")
            .unwrap_or_else(|_| DEFAULT_PRODUCT.to_string());
        let channel = std::env::var("AGENTOS_OTA_CHANNEL")
            .unwrap_or_else(|_| DEFAULT_CHANNEL.to_string());
        let pubkeys = std::env::var("AGENTOS_OTA_PUBKEYS")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(PUBKEYS_PATH));
        Self {
            base_url: base,
            product,
            channel,
            pubkeys_path: pubkeys,
        }
    }

    /// 底座安全包发布源（product=`agentos-base`）。
    pub fn base_security_from_env() -> Self {
        let mut s = Self::from_env();
        s.product = std::env::var("AGENTOS_OTA_BASE_PRODUCT")
            .unwrap_or_else(|_| DEFAULT_BASE_PRODUCT.to_string());
        s.channel = std::env::var("AGENTOS_OTA_BASE_CHANNEL")
            .unwrap_or_else(|_| DEFAULT_BASE_CHANNEL.to_string());
        s
    }

    pub fn latest_index_url(&self) -> String {
        format!(
            "{}/{}/{}/latest.json",
            self.base_url.trim_end_matches('/'),
            self.product,
            self.channel
        )
    }

    /// CDN 制品本地缓存文件名（与 publish 脚本前缀约定一致）。
    pub fn artifact_local_name(&self, version: &str) -> String {
        let prefix = if self.product == DEFAULT_PRODUCT {
            "agentx".to_string()
        } else {
            self.product.clone()
        };
        format!("{prefix}-{version}.tar.gz")
    }
}

/// 发布面 `latest.json`（与 OTA_RELEASE_SIGN 7 字段 + signature）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OtaReleaseIndex {
    pub product: String,
    pub channel: String,
    pub version: String,
    pub build: u64,
    pub artifact_sha256: String,
    pub artifact_size: u64,
    pub download_url: String,
    /// 标准 base64 Ed25519 签名
    pub signature: String,
    #[serde(default)]
    pub alg: Option<String>,
    #[serde(default)]
    pub released_at: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

impl OtaReleaseIndex {
    pub fn to_manifest(&self) -> OtaManifest {
        OtaManifest {
            product: self.product.clone(),
            channel: self.channel.clone(),
            version: self.version.clone(),
            build: self.build,
            artifact_sha256: self.artifact_sha256.clone(),
            artifact_size: self.artifact_size,
            download_url: self.download_url.clone(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OtaProductError {
    #[error("source: {0}")]
    Source(String),
    #[error("http: {0}")]
    Http(String),
    #[error("parse: {0}")]
    Parse(String),
    #[error("verify: {0}")]
    Verify(#[from] OtaVerifyError),
    #[error("upgrade: {0}")]
    Upgrade(#[from] UpgradeError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("no update available")]
    NoUpdate,
    #[error("already on latest {0}")]
    AlreadyLatest(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct OtaStatusView {
    pub source: OtaSourceConfig,
    pub current_version: String,
    pub installed_binary: Option<String>,
    pub pubkeys_present: bool,
    pub decision: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct OtaCheckResult {
    pub update_available: bool,
    pub current_version: String,
    pub latest: Option<OtaReleaseIndex>,
    pub latest_index_url: String,
    pub blocked: bool,
    pub blocked_reason: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OtaApplyResult {
    pub ok: bool,
    pub from_version: String,
    pub to_version: String,
    pub plan_id: Option<String>,
    pub message: String,
}

fn http_client() -> Result<reqwest::blocking::Client, OtaProductError> {
    reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(180))
        .user_agent(format!("agentos-x-ota/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| OtaProductError::Http(e.to_string()))
}

/// 当前本机产品版本（OTA check / apply 用）。
///
/// **优先 order（与 ota-check.sh / UpgradeExecutor 戳一致）**：
/// 1. `$AGENTX_HOME/runtime.version` · `version`
/// 2. `/opt/agentx/runtime.version` · `/opt/agentx/version` · `/etc/agentx/version`
/// 3. `identity.json` 的 version（可能陈旧；不得压过戳文件）
/// 4. CARGO_PKG_VERSION
///
/// 历史 bug：先读 identity → 升完 identity 未写 → API 与 UI 版本不一致 / 假「已最新」。
pub fn current_installed_version(home: &Path) -> String {
    let candidates = [
        home.join("runtime.version"),
        home.join("version"),
        PathBuf::from("/opt/agentx/runtime.version"),
        PathBuf::from("/opt/agentx/version"),
        PathBuf::from("/etc/agentx/version"),
    ];
    for p in &candidates {
        if let Ok(v) = std::fs::read_to_string(p).map(|s| s.trim().to_string()) {
            if !v.is_empty() {
                return v;
            }
        }
    }
    let id_path = home.join("identity").join("identity.json");
    if let Ok(raw) = std::fs::read_to_string(&id_path) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(ver) = v.get("version").and_then(|x| x.as_str()) {
                if !ver.is_empty() {
                    return ver.to_string();
                }
            }
        }
    }
    env!("CARGO_PKG_VERSION").to_string()
}

/// 底座安全包本机版本：`$AGENTX_HOME/base-security.version` → `/etc/agentx/…` → `0.0.0`。
pub fn current_base_security_version(home: &Path) -> String {
    for p in [
        home.join(BASE_SECURITY_VERSION_REL),
        PathBuf::from("/etc/agentx/base-security.version"),
    ] {
        if let Ok(v) = std::fs::read_to_string(&p).map(|s| s.trim().to_string()) {
            if !v.is_empty() {
                return v;
            }
        }
    }
    "0.0.0".to_string()
}

pub fn ota_status(home: &Path) -> OtaStatusView {
    let source = OtaSourceConfig::from_env();
    let bin = home.join("bin").join(if cfg!(windows) {
        "agentx.exe"
    } else {
        "agentx"
    });
    let installed = if bin.exists() {
        Some(bin.display().to_string())
    } else {
        None
    };
    OtaStatusView {
        current_version: current_installed_version(home),
        installed_binary: installed,
        pubkeys_present: source.pubkeys_path.is_file(),
        source,
        decision: "installed_instances_upgrade_via_ota_only",
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct OtaBaseStatusView {
    pub source: OtaSourceConfig,
    pub current_version: String,
    pub pubkeys_present: bool,
    pub decision: &'static str,
    pub kind: &'static str,
}

pub fn ota_base_status(home: &Path) -> OtaBaseStatusView {
    let source = OtaSourceConfig::base_security_from_env();
    OtaBaseStatusView {
        current_version: current_base_security_version(home),
        pubkeys_present: source.pubkeys_path.is_file(),
        source,
        decision: "base_security_via_signed_ota_only",
        kind: "base-security",
    }
}

/// 从发布源拉 latest.json（不下载制品）。
pub fn fetch_latest_index(source: &OtaSourceConfig) -> Result<OtaReleaseIndex, OtaProductError> {
    let url = source.latest_index_url();
    let client = http_client()?;
    let resp = client
        .get(&url)
        .send()
        .map_err(|e| OtaProductError::Http(format!("GET {url}: {e}")))?;
    if resp.status().as_u16() == 404 {
        return Err(OtaProductError::Source(format!(
            "no release index at {url} (publish latest.json first)"
        )));
    }
    if !resp.status().is_success() {
        return Err(OtaProductError::Http(format!(
            "GET {url} HTTP {}",
            resp.status()
        )));
    }
    let body = resp
        .text()
        .map_err(|e| OtaProductError::Http(e.to_string()))?;
    let idx: OtaReleaseIndex =
        serde_json::from_str(&body).map_err(|e| OtaProductError::Parse(format!("{e}: {body}")))?;
    // 基础字段校验
    idx.to_manifest()
        .validate()
        .map_err(OtaProductError::Verify)?;
    if idx.signature.trim().is_empty() {
        return Err(OtaProductError::Source(
            "latest.json missing signature (unsigned release refused)".into(),
        ));
    }
    Ok(idx)
}

/// 下载制品到 home/upgrade_downloads，返回本地路径。
pub fn download_artifact(
    home: &Path,
    release: &OtaReleaseIndex,
) -> Result<PathBuf, OtaProductError> {
    let source = OtaSourceConfig {
        base_url: String::new(),
        product: release.product.clone(),
        channel: release.channel.clone(),
        pubkeys_path: PathBuf::new(),
    };
    download_artifact_with_source(home, release, &source)
}

pub fn download_artifact_with_source(
    home: &Path,
    release: &OtaReleaseIndex,
    source: &OtaSourceConfig,
) -> Result<PathBuf, OtaProductError> {
    let dir = home.join("upgrade_downloads");
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join(source.artifact_local_name(&release.version));
    let client = http_client()?;
    let resp = client
        .get(&release.download_url)
        .send()
        .map_err(|e| OtaProductError::Http(format!("download {}: {e}", release.download_url)))?;
    if !resp.status().is_success() {
        return Err(OtaProductError::Http(format!(
            "download HTTP {} url={}",
            resp.status(),
            release.download_url
        )));
    }
    let bytes = resp
        .bytes()
        .map_err(|e| OtaProductError::Http(e.to_string()))?;
    if bytes.len() as u64 != release.artifact_size && release.artifact_size > 0 {
        // soft warn only if size mismatch extreme; still verify sha256 hard
        tracing::warn!(
            expected = release.artifact_size,
            actual = bytes.len(),
            "artifact_size mismatch (will still verify sha256)"
        );
    }
    let actual = hex::encode(Sha256::digest(&bytes));
    if !actual.eq_ignore_ascii_case(release.artifact_sha256.trim()) {
        return Err(OtaProductError::Verify(OtaVerifyError::ArtifactHashMismatch {
            expected: release.artifact_sha256.clone(),
            actual,
        }));
    }
    std::fs::write(&dest, &bytes)?;
    Ok(dest)
}

fn check_for_update_with_source(
    source: &OtaSourceConfig,
    current: String,
) -> Result<OtaCheckResult, OtaProductError> {
    let index_url = source.latest_index_url();
    let latest = match fetch_latest_index(source) {
        Ok(l) => l,
        Err(e) => {
            return Ok(OtaCheckResult {
                update_available: false,
                current_version: current,
                latest: None,
                latest_index_url: index_url,
                blocked: true,
                blocked_reason: Some(e.to_string()),
                message: format!("无法从发布源读取更新：{e}"),
            });
        }
    };

    let pubkeys_ok = source.pubkeys_path.is_file();
    if !pubkeys_ok {
        return Ok(OtaCheckResult {
            update_available: false,
            current_version: current,
            latest: Some(latest),
            latest_index_url: index_url,
            blocked: true,
            blocked_reason: Some("ota_pubkeys_missing".into()),
            message: format!(
                "缺少验签公钥 {}，无法安全升级",
                source.pubkeys_path.display()
            ),
        });
    }

    let available = match ota_verify::check_not_downgrade(&latest.to_manifest(), &current, false) {
        Ok(()) => true,
        Err(OtaVerifyError::DowngradeRejected { .. }) => false,
        Err(e) => {
            return Ok(OtaCheckResult {
                update_available: false,
                current_version: current,
                latest: Some(latest),
                latest_index_url: index_url,
                blocked: true,
                blocked_reason: Some(e.to_string()),
                message: e.to_string(),
            });
        }
    };

    let message = if available {
        format!(
            "发现新版本 {} (build {})，可升级",
            latest.version, latest.build
        )
    } else {
        format!(
            "已是最新或更高版本（当前 {current}，远端 {}）",
            latest.version
        )
    };

    Ok(OtaCheckResult {
        update_available: available,
        current_version: current,
        latest: Some(latest),
        latest_index_url: index_url,
        blocked: false,
        blocked_reason: None,
        message,
    })
}

/// 检查是否有可用更新（相对 current_version）。
pub fn check_for_update(home: &Path) -> Result<OtaCheckResult, OtaProductError> {
    let source = OtaSourceConfig::from_env();
    let current = current_installed_version(home);
    check_for_update_with_source(&source, current)
}

/// 检查底座安全包更新（product=`agentos-base`）。
pub fn check_for_base_update(home: &Path) -> Result<OtaCheckResult, OtaProductError> {
    let source = OtaSourceConfig::base_security_from_env();
    let current = current_base_security_version(home);
    check_for_update_with_source(&source, current)
}

fn apply_update_with_source(
    home: &Path,
    source: &OtaSourceConfig,
    from: String,
    force_downgrade: bool,
    version_stamp: &Path,
) -> Result<OtaApplyResult, OtaProductError> {
    let release = fetch_latest_index(source)?;
    if !force_downgrade {
        ota_verify::check_not_downgrade(&release.to_manifest(), &from, false)?;
    }

    let package = download_artifact_with_source(home, &release, source)?;
    let bytes = std::fs::read(&package)?;
    let (pubkeys, _) = ota_verify::load_pubkeys_from_file(&source.pubkeys_path)?;
    ota_verify::verify_ota_chain(
        &release.to_manifest(),
        &release.signature,
        &pubkeys,
        &bytes,
        &from,
        force_downgrade,
    )?;

    let mut executor = UpgradeExecutor::new(home.to_path_buf());
    executor.set_local_package_path(package);
    let ctx = OtaUpgradeContext::new(release.to_manifest(), release.signature.clone())
        .with_pubkeys_path(source.pubkeys_path.clone())
        .with_force_downgrade(force_downgrade);
    executor.set_ota_context(ctx);

    let plan = executor.create_plan(&from, &release.version, None, &[])?;
    let plan_id = plan.plan_id.clone();
    let result: UpgradePlan = executor.execute()?;

    use crate::upgrade::UpgradeStatus;
    match result.status {
        UpgradeStatus::Completed => {
            let stamp = format!("{}\n", release.version);
            let _ = std::fs::write(version_stamp, &stamp);
            // dual-write system stamps (best-effort; root OTA path always hits)
            let _ = std::fs::create_dir_all("/opt/agentx");
            let _ = std::fs::write("/opt/agentx/version", &stamp);
            let _ = std::fs::write("/opt/agentx/runtime.version", &stamp);
            let _ = std::fs::create_dir_all("/etc/agentx");
            let _ = std::fs::write("/etc/agentx/version", &stamp);
            Ok(OtaApplyResult {
                ok: true,
                from_version: from,
                to_version: release.version,
                plan_id: Some(plan_id),
                message: format!(
                    "OTA 升级完成：{} → {}（plan {} · product {}）",
                    result.from_version, result.to_version, result.plan_id, source.product
                ),
            })
        }
        UpgradeStatus::RolledBack => Ok(OtaApplyResult {
            ok: false,
            from_version: from,
            to_version: release.version,
            plan_id: Some(plan_id),
            message: format!(
                "OTA 升级失败已自动回滚：{} ↺ {}（plan {} · {}）",
                result.to_version,
                result.from_version,
                result.plan_id,
                result
                    .error
                    .unwrap_or_else(|| "step failed; checkpoint restored".into())
            ),
        }),
        other => Ok(OtaApplyResult {
            ok: false,
            from_version: from,
            to_version: release.version,
            plan_id: Some(plan_id),
            message: format!(
                "OTA 升级未完成 status={:?}：{}（plan {}）",
                other,
                result
                    .error
                    .unwrap_or_else(|| "unknown upgrade failure".into()),
                result.plan_id
            ),
        }),
    }
}

/// 完整应用：check → download → OtaUpgradeContext → UpgradeExecutor::execute。
pub fn apply_update(home: &Path, force_downgrade: bool) -> Result<OtaApplyResult, OtaProductError> {
    let source = OtaSourceConfig::from_env();
    let from = current_installed_version(home);
    apply_update_with_source(home, &source, from, force_downgrade, &home.join("version"))
}

/// 应用底座安全包 OTA（内核/tar/ntfs 等 · 可能需重启）。
pub fn apply_base_update(
    home: &Path,
    force_downgrade: bool,
) -> Result<OtaApplyResult, OtaProductError> {
    let source = OtaSourceConfig::base_security_from_env();
    let from = current_base_security_version(home);
    let mut result = apply_update_with_source(
        home,
        &source,
        from,
        force_downgrade,
        &home.join(BASE_SECURITY_VERSION_REL),
    )?;
    // best-effort system stamp（无 root 时忽略）
    let _ = std::fs::write(
        "/etc/agentx/base-security.version",
        format!("{}\n", result.to_version),
    );
    result.message.push_str(" · 若含内核更新请计划重启");
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn current_version_prefers_stamp_over_identity() {
        let mut home = std::env::temp_dir();
        home.push(format!(
            "agentx-ver-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(home.join("identity")).unwrap();
        std::fs::write(
            home.join("identity/identity.json"),
            r#"{"version":"9.9.9","agin":"t"}"#,
        )
        .unwrap();
        std::fs::write(home.join("version"), "1.3.22\n").unwrap();
        assert_eq!(current_installed_version(&home), "1.3.22");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn latest_index_url_shape() {
        let s = OtaSourceConfig {
            base_url: "https://downloads.aiagentnet.cloud/ota".into(),
            product: "agentx-runtime".into(),
            channel: "stable".into(),
            pubkeys_path: PathBuf::from("/etc/agentx/ota/pubkeys.ed25519"),
        };
        assert_eq!(
            s.latest_index_url(),
            "https://downloads.aiagentnet.cloud/ota/agentx-runtime/stable/latest.json"
        );
    }

    #[test]
    fn base_product_artifact_name() {
        let s = OtaSourceConfig {
            base_url: "https://downloads.aiagentnet.cloud/ota".into(),
            product: "agentos-base".into(),
            channel: "stable".into(),
            pubkeys_path: PathBuf::from("/etc/agentx/ota/pubkeys.ed25519"),
        };
        assert_eq!(s.artifact_local_name("0.1.0"), "agentos-base-0.1.0.tar.gz");
        assert_eq!(
            s.latest_index_url(),
            "https://downloads.aiagentnet.cloud/ota/agentos-base/stable/latest.json"
        );
    }
}
