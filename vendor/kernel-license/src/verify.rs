//! License 签名验证（Ed25519 / HMAC-SHA256）+ payload 字段提取工具。
//!
//! 本模块是纯函数库：所有 key/secret 通过参数传入，不直接读取 env。env 解析
//! 由调用层负责（例如企业OS app 在调用前从 `AGENTNET_LICENSE_KEY_ID` /
//! `AGENTNET_LICENSE_ED25519_PUBLIC_KEY` / `AGENTNET_LICENSE_SIGNING_SECRET`
//! 取值后传入）。

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::license::{ActivateLicenseRequest, LicenseDenialCode};

type HmacSha256 = Hmac<Sha256>;

/// 签名算法常量。
pub const ALGORITHM_ED25519: &str = "ed25519";
pub const ALGORITHM_HMAC_SHA256: &str = "hmac-sha256-test-or-configured";

/// 校验密钥配置。由调用方在调用 [`verify_license_signature`] 前组装好；env 解析
/// 由调用方负责，本 crate 不读环境变量。
#[derive(Debug, Clone)]
pub struct LicenseSigningKeys<'a> {
    /// 期望的 key_id（必须匹配 payload.signed_license.key_id）
    pub key_id: &'a str,
    /// Ed25519 公钥（URL-safe base64 no padding 编码的 32 字节）
    pub ed25519_public_key_b64: Option<&'a str>,
    /// HMAC-SHA256 共享密钥（明文）。仅用于测试或显式配置场景。
    pub hmac_secret: Option<&'a str>,
}

/// 核心校验：根据 payload 中声明的 algorithm 分派到 Ed25519 或 HMAC-SHA256。
///
/// 行为与企业OS app.rs 原 `verify_license_signature` 等价：
/// - 若 `keys.key_id` 为空或与 payload.signed_license.key_id 不匹配 → `UnknownKey`
/// - algorithm = `ed25519` → 调 [`verify_license_ed25519_signature`]
/// - algorithm = `hmac-sha256-test-or-configured` → 调 [`verify_license_hmac_signature`]
/// - 其他 → `InvalidSignature`
pub fn verify_license_signature(
    payload: &ActivateLicenseRequest,
    canonical_payload: &str,
    keys: &LicenseSigningKeys<'_>,
) -> Result<(), LicenseDenialCode> {
    let key_id = keys.key_id.trim();
    if key_id.is_empty() {
        return Err(LicenseDenialCode::UnknownKey);
    }
    if payload.signed_license.key_id != key_id {
        return Err(LicenseDenialCode::UnknownKey);
    }
    match payload.signed_license.algorithm.as_str() {
        ALGORITHM_ED25519 => {
            let public_key = keys
                .ed25519_public_key_b64
                .ok_or(LicenseDenialCode::UnknownKey)?;
            verify_license_ed25519_signature(payload, canonical_payload, public_key)
        }
        ALGORITHM_HMAC_SHA256 => {
            let secret = keys
                .hmac_secret
                .ok_or(LicenseDenialCode::InvalidSignature)?;
            verify_license_hmac_signature(payload, canonical_payload, secret)
        }
        _ => Err(LicenseDenialCode::InvalidSignature),
    }
}

/// Ed25519 签名校验。
///
/// `public_key_b64` 为 URL-safe base64 no padding 编码的 32 字节公钥。
pub fn verify_license_ed25519_signature(
    payload: &ActivateLicenseRequest,
    canonical_payload: &str,
    public_key_b64: &str,
) -> Result<(), LicenseDenialCode> {
    let public_key_bytes = URL_SAFE_NO_PAD
        .decode(public_key_b64.trim())
        .map_err(|_| LicenseDenialCode::InvalidSignature)?;
    let public_key_bytes: [u8; 32] = public_key_bytes
        .try_into()
        .map_err(|_| LicenseDenialCode::InvalidSignature)?;
    let verifying_key = VerifyingKey::from_bytes(&public_key_bytes)
        .map_err(|_| LicenseDenialCode::InvalidSignature)?;
    let signature_bytes = URL_SAFE_NO_PAD
        .decode(payload.signed_license.signature.trim())
        .map_err(|_| LicenseDenialCode::InvalidSignature)?;
    let signature =
        Signature::from_slice(&signature_bytes).map_err(|_| LicenseDenialCode::InvalidSignature)?;
    verifying_key
        .verify(canonical_payload.as_bytes(), &signature)
        .map_err(|_| LicenseDenialCode::InvalidSignature)
}

/// HMAC-SHA256 签名校验。
///
/// `secret` 为明文密钥；常数时间比较签名，避免 timing attack。
pub fn verify_license_hmac_signature(
    payload: &ActivateLicenseRequest,
    canonical_payload: &str,
    secret: &str,
) -> Result<(), LicenseDenialCode> {
    let Ok(mut mac) = <HmacSha256 as Mac>::new_from_slice(secret.trim().as_bytes()) else {
        return Err(LicenseDenialCode::InvalidSignature);
    };
    mac.update(canonical_payload.as_bytes());
    let expected_signature = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    if expected_signature.len() != payload.signed_license.signature.len() {
        return Err(LicenseDenialCode::InvalidSignature);
    }
    if !constant_time_eq::constant_time_eq(
        expected_signature.as_bytes(),
        payload.signed_license.signature.as_bytes(),
    ) {
        return Err(LicenseDenialCode::InvalidSignature);
    }
    Ok(())
}

/// 从 license payload JSON 中按 camelCase 或 snake_case key 提取 trimmed string。
///
/// 优先尝试 camel_key；找不到时回退到 snake_key。
pub fn license_payload_string(
    value: &serde_json::Value,
    camel_key: &str,
    snake_key: &str,
) -> Option<String> {
    value
        .get(camel_key)
        .or_else(|| value.get(snake_key))
        .and_then(|value| value.as_str())
        .map(str::trim)
        .map(str::to_string)
}

/// 从 license payload JSON 中按 camelCase 或 snake_case key 提取 bool（默认 false）。
pub fn license_payload_bool(value: &serde_json::Value, camel_key: &str, snake_key: &str) -> bool {
    value
        .get(camel_key)
        .or_else(|| value.get(snake_key))
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::license::LicenseSignatureEnvelope;
    use chrono::Utc;
    use ed25519_dalek::{Signer, SigningKey};
    use kernel_contracts::{PrincipalRef, PrincipalType};

    fn make_payload(algorithm: &str, key_id: &str, signature: &str) -> ActivateLicenseRequest {
        ActivateLicenseRequest {
            license_id: "lic_001".to_string(),
            signed_license: LicenseSignatureEnvelope {
                key_id: key_id.to_string(),
                algorithm: algorithm.to_string(),
                payload_hash: "deadbeef".to_string(),
                signature: signature.to_string(),
                signed_at: Utc::now(),
            },
            license_payload: serde_json::json!({"product": "enterprise_os"}),
            organization_id: "org_001".to_string(),
            deployment_fingerprint_hash: "fp_001".to_string(),
            activated_by: PrincipalRef::new("ops_001", PrincipalType::Human),
            observed_revision: Some(1),
            activated_at: Utc::now(),
        }
    }

    #[test]
    fn hmac_roundtrip_accepts_valid_signature() {
        let canonical = r#"{"license_id":"lic_001"}"#;
        let secret = "test_secret_2026";
        let mut mac = <HmacSha256 as Mac>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(canonical.as_bytes());
        let signature = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());

        let payload = make_payload(ALGORITHM_HMAC_SHA256, "k1", &signature);
        let keys = LicenseSigningKeys {
            key_id: "k1",
            ed25519_public_key_b64: None,
            hmac_secret: Some(secret),
        };
        assert!(verify_license_signature(&payload, canonical, &keys).is_ok());
    }

    #[test]
    fn hmac_rejects_bad_signature() {
        let canonical = r#"{"license_id":"lic_001"}"#;
        let secret = "test_secret_2026";
        let bogus_signature = URL_SAFE_NO_PAD.encode([0u8; 32]);

        let payload = make_payload(ALGORITHM_HMAC_SHA256, "k1", &bogus_signature);
        let keys = LicenseSigningKeys {
            key_id: "k1",
            ed25519_public_key_b64: None,
            hmac_secret: Some(secret),
        };
        assert_eq!(
            verify_license_signature(&payload, canonical, &keys),
            Err(LicenseDenialCode::InvalidSignature)
        );
    }

    #[test]
    fn ed25519_roundtrip_accepts_valid_signature() {
        let canonical = r#"{"license_id":"lic_001"}"#;
        let secret_bytes = [42u8; 32];
        let signing_key = SigningKey::from_bytes(&secret_bytes);
        let signature = signing_key.sign(canonical.as_bytes());
        let signature_b64 = URL_SAFE_NO_PAD.encode(signature.to_bytes());
        let public_key_b64 = URL_SAFE_NO_PAD.encode(signing_key.verifying_key().to_bytes());

        let payload = make_payload(ALGORITHM_ED25519, "k1", &signature_b64);
        let keys = LicenseSigningKeys {
            key_id: "k1",
            ed25519_public_key_b64: Some(&public_key_b64),
            hmac_secret: None,
        };
        assert!(verify_license_signature(&payload, canonical, &keys).is_ok());
    }

    #[test]
    fn ed25519_rejects_tampered_signature() {
        let canonical = r#"{"license_id":"lic_001"}"#;
        let secret_bytes = [42u8; 32];
        let signing_key = SigningKey::from_bytes(&secret_bytes);
        let signature = signing_key.sign(b"DIFFERENT_PAYLOAD");
        let signature_b64 = URL_SAFE_NO_PAD.encode(signature.to_bytes());
        let public_key_b64 = URL_SAFE_NO_PAD.encode(signing_key.verifying_key().to_bytes());

        let payload = make_payload(ALGORITHM_ED25519, "k1", &signature_b64);
        let keys = LicenseSigningKeys {
            key_id: "k1",
            ed25519_public_key_b64: Some(&public_key_b64),
            hmac_secret: None,
        };
        assert_eq!(
            verify_license_signature(&payload, canonical, &keys),
            Err(LicenseDenialCode::InvalidSignature)
        );
    }

    #[test]
    fn unknown_key_id_rejected() {
        let payload = make_payload(ALGORITHM_HMAC_SHA256, "k1", "anything");
        let keys = LicenseSigningKeys {
            key_id: "k2",
            ed25519_public_key_b64: None,
            hmac_secret: Some("anything"),
        };
        assert_eq!(
            verify_license_signature(&payload, "x", &keys),
            Err(LicenseDenialCode::UnknownKey)
        );

        let empty_keys = LicenseSigningKeys {
            key_id: "",
            ed25519_public_key_b64: None,
            hmac_secret: Some("anything"),
        };
        assert_eq!(
            verify_license_signature(&payload, "x", &empty_keys),
            Err(LicenseDenialCode::UnknownKey)
        );
    }

    #[test]
    fn unknown_algorithm_rejected() {
        let payload = make_payload("rsa-pkcs1", "k1", "anything");
        let keys = LicenseSigningKeys {
            key_id: "k1",
            ed25519_public_key_b64: Some("xxx"),
            hmac_secret: Some("xxx"),
        };
        assert_eq!(
            verify_license_signature(&payload, "x", &keys),
            Err(LicenseDenialCode::InvalidSignature)
        );
    }

    #[test]
    fn license_payload_string_camel_then_snake() {
        let v = serde_json::json!({"organizationId": "org_001"});
        assert_eq!(
            license_payload_string(&v, "organizationId", "organization_id"),
            Some("org_001".to_string())
        );
        let v = serde_json::json!({"organization_id": "  org_002  "});
        assert_eq!(
            license_payload_string(&v, "organizationId", "organization_id"),
            Some("org_002".to_string())
        );
        let v = serde_json::json!({});
        assert_eq!(
            license_payload_string(&v, "organizationId", "organization_id"),
            None
        );
    }

    #[test]
    fn license_payload_bool_fallback_false() {
        let v = serde_json::json!({"isActive": true});
        assert!(license_payload_bool(&v, "isActive", "is_active"));
        let v = serde_json::json!({"is_active": false});
        assert!(!license_payload_bool(&v, "isActive", "is_active"));
        let v = serde_json::json!({});
        assert!(!license_payload_bool(&v, "isActive", "is_active"));
    }
}
