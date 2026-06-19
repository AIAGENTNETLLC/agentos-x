//! OTA manifest Ed25519 验签链（B-1 T3·镜像侧）。
//!
//! 契约：`地基/文档/对接契约/OTA_RELEASE_SIGN.md`（canonical=换行分隔 key=value·7 字段·
//! 魔串 `agentos-ota-manifest-v1` 第一行；Ed25519 直接签 canonical UTF-8 裸字节，**不预 SHA256**；
//! signature/pubkey 均为标准 base64）。
//!
//! 镜像侧验证链（顺序·任一失败拒升级·见契约 §2.2）：
//!   1. 拿到 manifest 7 字段 + signature
//!   2. **本地按字段重构 canonical**（不信传入的 canonical 串，防 drift / 注入）
//!   3. Ed25519 验签：遍历烤进 `/etc/agentx/ota/pubkeys.ed25519` 的每个公钥，任一验过即接受
//!   4. `artifact_sha256` == 本地实算 SHA256(下载制品)
//!   5. `version` > 当前已装（拒降级·除非显式 force）
//!
//! 本模块只持 ① canonical 构造（与树根侧 ota_sign.rs 同一规则·单一源）② 字段合法性校验
//! ③ Ed25519 验签 ④ artifact sha256 比对 ⑤ 拒降级版本比较。下载/落系统由调用方（upgrade.rs）做。

use base64::Engine as _;
use sha2::{Digest, Sha256};

/// canonical 格式版本魔串（域分隔·防跨用途签名重放）。增字段必须升 v2。
const OTA_MANIFEST_MAGIC: &str = "agentos-ota-manifest-v1";

/// 烤进镜像的公钥文件（每行一个标准 base64 Ed25519 公钥·多行=多公钥并存轮换）。
pub const PUBKEYS_PATH: &str = "/etc/agentx/ota/pubkeys.ed25519";

#[derive(Debug, thiserror::Error)]
pub enum OtaVerifyError {
    /// 字段合法性校验失败（§1.2 规则：含换行 / sha256 格式 / 数字解析 / 空值）。
    #[error("manifest 字段非法: {0}")]
    InvalidField(String),
    /// 公钥文件读取 / 解析失败，或没有任何可用公钥。
    #[error("公钥不可用: {0}")]
    NoUsablePubkey(String),
    /// signature base64 解码或长度错误。
    #[error("签名格式非法: {0}")]
    BadSignature(String),
    /// 遍历所有烤进公钥都验不过。
    #[error("Ed25519 验签失败: 烤进的 {0} 个公钥均不匹配")]
    SignatureRejected(usize),
    /// artifact_sha256 与本地实算不符。
    #[error("制品 sha256 不符: manifest={expected}, 本地实算={actual}")]
    ArtifactHashMismatch { expected: String, actual: String },
    /// 拒降级：目标版本 <= 当前已装（且未 force）。
    #[error("拒降级: 目标版本 {to} 不高于当前已装 {current}（如确需降级用 force）")]
    DowngradeRejected { to: String, current: String },
    /// 版本号无法语义解析。
    #[error("版本号无法解析: {0}")]
    UnparseableVersion(String),
}

/// OTA manifest 的 7 个签名字段（与契约 §1.1 一一对应）。
///
/// 验签**只信这 7 个字段**重构出的 canonical，不信任何传入的 canonical 串。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtaManifest {
    pub product: String,
    pub channel: String,
    pub version: String,
    pub build: u64,
    pub artifact_sha256: String,
    pub artifact_size: u64,
    pub download_url: String,
}

impl OtaManifest {
    /// 字段合法性校验（契约 §1.2 规则·签发端点与镜像侧同规则）。
    /// - 任一 string 含 `\n`(0x0A) 或 `\r`(0x0D) → 拒绝
    /// - `artifact_sha256` 必须匹配 `^[0-9a-f]{64}$`
    /// - 各 string 非空（build / artifact_size 为 u64 已由类型保证十进制）
    /// - `artifact_size` > 0
    pub fn validate(&self) -> Result<(), OtaVerifyError> {
        let no_newline = |name: &str, v: &str| -> Result<(), OtaVerifyError> {
            if v.is_empty() {
                return Err(OtaVerifyError::InvalidField(format!("{name} 为空")));
            }
            if v.contains('\n') || v.contains('\r') {
                return Err(OtaVerifyError::InvalidField(format!(
                    "{name} 含换行符（CR/LF）"
                )));
            }
            Ok(())
        };
        no_newline("product", &self.product)?;
        no_newline("channel", &self.channel)?;
        no_newline("version", &self.version)?;
        no_newline("download_url", &self.download_url)?;

        // artifact_sha256：严格 64 位小写 hex
        let sha = &self.artifact_sha256;
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err(OtaVerifyError::InvalidField(format!(
                "artifact_sha256 非 64 位小写 hex: {sha}"
            )));
        }
        if self.artifact_size == 0 {
            return Err(OtaVerifyError::InvalidField(
                "artifact_size 必须 > 0".to_string(),
            ));
        }
        Ok(())
    }

    /// 本地重构 canonical bytes（契约 §1.2·与树根侧 ota_sign.rs 同一规则·单一源）。
    ///
    /// = 9 行（魔串 + 7 字段）用单个 `\n`(LF) 连接，无行尾、无尾随换行、无 BOM、无多余空格，UTF-8。
    /// 调用前应先 `validate()`（确保无换行注入），此函数本身只做拼接。
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let canonical = format!(
            "{OTA_MANIFEST_MAGIC}\n\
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
            self.download_url,
        );
        canonical.into_bytes()
    }
}

/// 从烤进的 `pubkeys.ed25519` 文件加载所有公钥（每行一个标准 base64 32-byte Ed25519 公钥）。
///
/// 忽略空行与 `#` 注释行；非法行（base64 解不出 / 非 32 字节）跳过但记一笔。
/// 返回 `(可用公钥, 跳过的非法行数)`。无任何可用公钥时返回 `NoUsablePubkey`。
pub fn load_pubkeys_from_file(
    path: &std::path::Path,
) -> Result<(Vec<ed25519_dalek::VerifyingKey>, usize), OtaVerifyError> {
    let content = std::fs::read_to_string(path)
        .map_err(|e| OtaVerifyError::NoUsablePubkey(format!("读 {} 失败: {e}", path.display())))?;
    parse_pubkeys(&content)
}

/// 解析公钥文本（每行一个 base64 公钥），便于测试与文件加载共用。
pub fn parse_pubkeys(
    content: &str,
) -> Result<(Vec<ed25519_dalek::VerifyingKey>, usize), OtaVerifyError> {
    let mut keys = Vec::new();
    let mut skipped = 0usize;
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match decode_verifying_key(line) {
            Ok(vk) => keys.push(vk),
            Err(_) => skipped += 1,
        }
    }
    if keys.is_empty() {
        return Err(OtaVerifyError::NoUsablePubkey(format!(
            "无任何可用公钥（跳过 {skipped} 个非法行）"
        )));
    }
    Ok((keys, skipped))
}

/// 标准 base64 → Ed25519 VerifyingKey（32 raw bytes）。
fn decode_verifying_key(b64: &str) -> Result<ed25519_dalek::VerifyingKey, OtaVerifyError> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|e| OtaVerifyError::NoUsablePubkey(format!("公钥 base64 解码失败: {e}")))?;
    let arr: [u8; 32] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| OtaVerifyError::NoUsablePubkey(format!("公钥非 32 字节: {} 字节", bytes.len())))?;
    ed25519_dalek::VerifyingKey::from_bytes(&arr)
        .map_err(|e| OtaVerifyError::NoUsablePubkey(format!("公钥非法 Ed25519 点: {e}")))
}

/// Ed25519 验签（契约 §2.2 步骤 2-3）：本地重构 canonical → 遍历公钥任一验过即可。
///
/// `signature_b64` = 64 字节签名的标准 base64。
/// 用 `verify_strict`（拒非规范 S / 小阶点·更严格防伪造）。
pub fn verify_signature(
    manifest: &OtaManifest,
    signature_b64: &str,
    pubkeys: &[ed25519_dalek::VerifyingKey],
) -> Result<(), OtaVerifyError> {
    manifest.validate()?;
    let sig_bytes = base64::engine::general_purpose::STANDARD
        .decode(signature_b64.trim())
        .map_err(|e| OtaVerifyError::BadSignature(format!("base64 解码失败: {e}")))?;
    let sig_arr: [u8; 64] = sig_bytes
        .as_slice()
        .try_into()
        .map_err(|_| OtaVerifyError::BadSignature(format!("签名非 64 字节: {} 字节", sig_bytes.len())))?;
    let signature = ed25519_dalek::Signature::from_bytes(&sig_arr);

    let canonical = manifest.canonical_bytes();
    for vk in pubkeys {
        if vk.verify_strict(&canonical, &signature).is_ok() {
            return Ok(());
        }
    }
    Err(OtaVerifyError::SignatureRejected(pubkeys.len()))
}

/// artifact_sha256 == 本地实算 SHA256（契约 §2.2 步骤 4）。
///
/// `artifact_bytes` = 已下载到本地的制品全量字节。
pub fn verify_artifact_sha256(
    manifest: &OtaManifest,
    artifact_bytes: &[u8],
) -> Result<(), OtaVerifyError> {
    let actual = hex::encode(Sha256::digest(artifact_bytes));
    if !actual.eq_ignore_ascii_case(manifest.artifact_sha256.trim()) {
        return Err(OtaVerifyError::ArtifactHashMismatch {
            expected: manifest.artifact_sha256.clone(),
            actual,
        });
    }
    Ok(())
}

/// 拒降级（契约 §2.2 步骤 5）：manifest.version 必须 > current_installed_version。
///
/// `force=true` 时跳过本检查（显式降级·调用方需带 --force）。版本按点分十进制语义比较
/// （复用 upgrade.rs 同范式：逐段 u32，缺位补 0）。版本相等也视为拒升级（非更高版本）。
pub fn check_not_downgrade(
    manifest: &OtaManifest,
    current_installed_version: &str,
    force: bool,
) -> Result<(), OtaVerifyError> {
    if force {
        return Ok(());
    }
    let to = parse_semver(&manifest.version)?;
    let current = parse_semver(current_installed_version)?;
    if version_cmp(&to, &current) == std::cmp::Ordering::Greater {
        Ok(())
    } else {
        Err(OtaVerifyError::DowngradeRejected {
            to: manifest.version.clone(),
            current: current_installed_version.to_string(),
        })
    }
}

/// 点分十进制版本解析（去前导 `v`·逐段 u32）。任一段非数字 → UnparseableVersion。
fn parse_semver(v: &str) -> Result<Vec<u32>, OtaVerifyError> {
    let trimmed = v.trim().trim_start_matches('v');
    if trimmed.is_empty() {
        return Err(OtaVerifyError::UnparseableVersion(v.to_string()));
    }
    trimmed
        .split('.')
        .map(|p| p.parse::<u32>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| OtaVerifyError::UnparseableVersion(v.to_string()))
}

/// 逐段比较（缺位补 0），返回 a 相对 b 的序。
fn version_cmp(a: &[u32], b: &[u32]) -> std::cmp::Ordering {
    let len = a.len().max(b.len());
    for i in 0..len {
        let av = a.get(i).copied().unwrap_or(0);
        let bv = b.get(i).copied().unwrap_or(0);
        match av.cmp(&bv) {
            std::cmp::Ordering::Equal => continue,
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}

/// 验签链一站式（契约 §2.2 全链·顺序固定·任一失败拒升级）。
///
/// 调用方先下载 manifest 7 字段 + signature + 制品字节，传入 + 当前已装版本 + force 标志。
/// 顺序：字段校验 → Ed25519 验签 → artifact sha256 → 拒降级。任一步失败返回对应错误。
pub fn verify_ota_chain(
    manifest: &OtaManifest,
    signature_b64: &str,
    pubkeys: &[ed25519_dalek::VerifyingKey],
    artifact_bytes: &[u8],
    current_installed_version: &str,
    force: bool,
) -> Result<(), OtaVerifyError> {
    // 1+2+3：字段校验（validate 内含）→ 本地重构 canonical → Ed25519 遍历公钥验签
    verify_signature(manifest, signature_b64, pubkeys)?;
    // 4：artifact_sha256 == 本地实算
    verify_artifact_sha256(manifest, artifact_bytes)?;
    // 5：拒降级（force 跳过）
    check_not_downgrade(manifest, current_installed_version, force)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use ed25519_dalek::{Signer, SigningKey};

    /// 树根上线交付的真公钥（契约 §7·key_id=ota-2026-06）。
    const REAL_PUBKEY_B64: &str = "slk2MgMQOLjV0655uME4sndOE3xw2QW0OPT95BS53hk=";

    /// 固定测试私钥 seed（32 字节·确定性·仅测试用·非任何真私钥）。
    const TEST_SEED: [u8; 32] = [7u8; 32];

    fn test_manifest() -> OtaManifest {
        OtaManifest {
            product: "agentos-x".to_string(),
            channel: "stable".to_string(),
            version: "1.2.0".to_string(),
            build: 42,
            // 任意 64 hex（sign 测试里会被 artifact 实算覆盖的另一组测试单独造）
            artifact_sha256: "a".repeat(64),
            artifact_size: 12_345_678,
            download_url: "https://releases.example/agentos-x/1.2.0.tar.gz".to_string(),
        }
    }

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[test]
    fn test_canonical_format_exact() {
        let m = test_manifest();
        let canonical = String::from_utf8(m.canonical_bytes()).unwrap();
        let expected = "agentos-ota-manifest-v1\n\
                        product=agentos-x\n\
                        channel=stable\n\
                        version=1.2.0\n\
                        build=42\n\
                        artifact_sha256=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n\
                        artifact_size=12345678\n\
                        download_url=https://releases.example/agentos-x/1.2.0.tar.gz";
        assert_eq!(canonical, expected);
        // 无尾随换行
        assert!(!canonical.ends_with('\n'));
    }

    #[test]
    fn test_real_pubkey_decodes_to_32_bytes() {
        let vk = decode_verifying_key(REAL_PUBKEY_B64).expect("真公钥应解出合法 Ed25519 点");
        assert_eq!(vk.to_bytes().len(), 32);
    }

    #[test]
    fn test_verify_ok_with_test_signing_key() {
        let sk = SigningKey::from_bytes(&TEST_SEED);
        let vk = sk.verifying_key();
        let m = test_manifest();
        let sig = sk.sign(&m.canonical_bytes()); // 直接签 canonical 裸字节·不预 SHA256
        let sig_b64 = b64(&sig.to_bytes());
        verify_signature(&m, &sig_b64, &[vk]).expect("自签应验过");
    }

    #[test]
    fn test_reject_tampered_manifest() {
        let sk = SigningKey::from_bytes(&TEST_SEED);
        let vk = sk.verifying_key();
        let m = test_manifest();
        let sig = sk.sign(&m.canonical_bytes());
        let sig_b64 = b64(&sig.to_bytes());

        // 篡改 version → canonical 变 → 验签必败
        let mut tampered = m.clone();
        tampered.version = "9.9.9".to_string();
        let err = verify_signature(&tampered, &sig_b64, &[vk]).unwrap_err();
        assert!(matches!(err, OtaVerifyError::SignatureRejected(_)));
    }

    #[test]
    fn test_reject_wrong_pubkey() {
        let sk = SigningKey::from_bytes(&TEST_SEED);
        let m = test_manifest();
        let sig = sk.sign(&m.canonical_bytes());
        let sig_b64 = b64(&sig.to_bytes());
        // 用真公钥（非测试私钥对应的公钥）验测试私钥的签名 → 必败
        let real_vk = decode_verifying_key(REAL_PUBKEY_B64).unwrap();
        let err = verify_signature(&m, &sig_b64, &[real_vk]).unwrap_err();
        assert!(matches!(err, OtaVerifyError::SignatureRejected(1)));
    }

    #[test]
    fn test_multi_pubkey_any_passes() {
        // 轮换场景：烤进两个公钥（真公钥 + 测试公钥），测试私钥签的包应被测试公钥验过。
        let sk = SigningKey::from_bytes(&TEST_SEED);
        let vk = sk.verifying_key();
        let m = test_manifest();
        let sig = sk.sign(&m.canonical_bytes());
        let sig_b64 = b64(&sig.to_bytes());
        let real_vk = decode_verifying_key(REAL_PUBKEY_B64).unwrap();
        verify_signature(&m, &sig_b64, &[real_vk, vk]).expect("任一公钥验过即接受");
    }

    #[test]
    fn test_bad_signature_format() {
        let real_vk = decode_verifying_key(REAL_PUBKEY_B64).unwrap();
        let m = test_manifest();
        // 非 64 字节签名
        let short = b64(&[1u8; 10]);
        assert!(matches!(
            verify_signature(&m, &short, &[real_vk]).unwrap_err(),
            OtaVerifyError::BadSignature(_)
        ));
    }

    #[test]
    fn test_invalid_field_rejected_before_verify() {
        let real_vk = decode_verifying_key(REAL_PUBKEY_B64).unwrap();
        let mut m = test_manifest();
        m.download_url = "https://x\ninjected=evil".to_string(); // 换行注入
        let err = verify_signature(&m, &b64(&[0u8; 64]), &[real_vk]).unwrap_err();
        assert!(matches!(err, OtaVerifyError::InvalidField(_)));

        // 非法 sha256
        let mut m2 = test_manifest();
        m2.artifact_sha256 = "XYZ".to_string();
        assert!(matches!(m2.validate().unwrap_err(), OtaVerifyError::InvalidField(_)));

        // 大写 hex 也算非法（契约要求小写）
        let mut m3 = test_manifest();
        m3.artifact_sha256 = "A".repeat(64);
        assert!(matches!(m3.validate().unwrap_err(), OtaVerifyError::InvalidField(_)));

        // artifact_size = 0
        let mut m4 = test_manifest();
        m4.artifact_size = 0;
        assert!(matches!(m4.validate().unwrap_err(), OtaVerifyError::InvalidField(_)));
    }

    #[test]
    fn test_artifact_sha256_match_and_mismatch() {
        let artifact = b"agentos-x release tarball bytes";
        let real_sha = hex::encode(Sha256::digest(artifact));
        let mut m = test_manifest();
        m.artifact_sha256 = real_sha;
        verify_artifact_sha256(&m, artifact).expect("实算匹配应过");

        // 篡改制品 → sha256 不符
        let err = verify_artifact_sha256(&m, b"tampered bytes").unwrap_err();
        assert!(matches!(err, OtaVerifyError::ArtifactHashMismatch { .. }));
    }

    #[test]
    fn test_downgrade_rejected() {
        let mut m = test_manifest();
        m.version = "1.1.0".to_string();
        // 当前已装 1.2.0 → 1.1.0 是降级 → 拒
        let err = check_not_downgrade(&m, "1.2.0", false).unwrap_err();
        assert!(matches!(err, OtaVerifyError::DowngradeRejected { .. }));
        // 同版本也拒（非更高）
        m.version = "1.2.0".to_string();
        assert!(matches!(
            check_not_downgrade(&m, "1.2.0", false).unwrap_err(),
            OtaVerifyError::DowngradeRejected { .. }
        ));
        // force 显式降级 → 放行
        check_not_downgrade(&m, "1.2.0", true).expect("force 应跳过拒降级");
    }

    #[test]
    fn test_upgrade_allowed() {
        let mut m = test_manifest();
        m.version = "1.3.0".to_string();
        check_not_downgrade(&m, "1.2.0", false).expect("更高版本应放行");
        // 多段差异
        m.version = "1.2.1".to_string();
        check_not_downgrade(&m, "1.2.0", false).expect("patch 更高应放行");
    }

    #[test]
    fn test_parse_pubkeys_skips_comments_and_blanks() {
        let content = format!(
            "# ota-2026-06\n{REAL_PUBKEY_B64}\n\n  # 注释\nnot-valid-base64-!!!\n"
        );
        let (keys, skipped) = parse_pubkeys(&content).unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(skipped, 1); // not-valid-base64 行被跳过
    }

    #[test]
    fn test_parse_pubkeys_empty_errors() {
        assert!(matches!(
            parse_pubkeys("# 只有注释\n\n").unwrap_err(),
            OtaVerifyError::NoUsablePubkey(_)
        ));
    }

    #[test]
    fn test_full_chain_ok() {
        let sk = SigningKey::from_bytes(&TEST_SEED);
        let vk = sk.verifying_key();
        let artifact = b"full chain artifact bytes";
        let m = OtaManifest {
            product: "agentos-x".to_string(),
            channel: "stable".to_string(),
            version: "2.0.0".to_string(),
            build: 100,
            artifact_sha256: hex::encode(Sha256::digest(artifact)),
            artifact_size: artifact.len() as u64,
            download_url: "https://releases.example/2.0.0.tar.gz".to_string(),
        };
        let sig = sk.sign(&m.canonical_bytes());
        let sig_b64 = b64(&sig.to_bytes());
        verify_ota_chain(&m, &sig_b64, &[vk], artifact, "1.9.0", false)
            .expect("全链应通过");
    }

    #[test]
    fn test_full_chain_stops_at_first_failure() {
        let sk = SigningKey::from_bytes(&TEST_SEED);
        let vk = sk.verifying_key();
        let artifact = b"bytes";
        let m = OtaManifest {
            product: "agentos-x".to_string(),
            channel: "stable".to_string(),
            version: "0.5.0".to_string(), // 降级
            build: 1,
            artifact_sha256: hex::encode(Sha256::digest(artifact)),
            artifact_size: artifact.len() as u64,
            download_url: "https://releases.example/0.5.0.tar.gz".to_string(),
        };
        let sig = sk.sign(&m.canonical_bytes());
        let sig_b64 = b64(&sig.to_bytes());
        // 签名 + sha256 都对，但版本降级 → 链在最后一步拒
        let err = verify_ota_chain(&m, &sig_b64, &[vk], artifact, "1.0.0", false).unwrap_err();
        assert!(matches!(err, OtaVerifyError::DowngradeRejected { .. }));
    }
}
