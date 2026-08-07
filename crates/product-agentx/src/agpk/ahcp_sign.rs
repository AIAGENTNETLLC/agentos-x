//! Official AHCP package signing / verification (Ed25519).
//!
//! Wire format for `agpk.json` → `ahcp.signature`:
//!   `ed25519:v1:<key_id>:<base64url_or_std_sig>`
//!
//! Message (UTF-8):
//! ```text
//! AGPK-AHCP-v1
//! id=<package_id>
//! version=<version>
//! digests_sha256=<sha256 hex of DIGESTS file bytes>
//! ```
//!
//! Official packages MUST be signed with AgentNet keys so install does not
//! require `unsigned_ack` / checkbox Y. Third-party packages may remain unsigned.

use super::types::{AgpkError, AgpkErrorCode};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;

/// Official production key id (2026-08).
pub const OFFICIAL_KEY_ID: &str = "ahcp-2026-08";

/// Base64 (std) raw 32-byte Ed25519 public key for `ahcp-2026-08`.
/// Private key: `secrets/agpk_ahcp_signing_ed25519.env` (never in git).
const OFFICIAL_PUB_B64: &str = "bfx7wT5OjOmVywPHhTz7DTTbb2PaYu9Tp/zMZoU8O84=";

/// Dev-only key id used by `scaffold_sample(..., signed=true)`.
pub const DEV_SAMPLE_KEY_ID: &str = "ahcp-dev-sample";

/// Deterministic 32-byte seed for scaffold/tests (NOT for market packages).
const DEV_SAMPLE_SEED: [u8; 32] = *b"agentnet-agpk-dev-sample-seed-01";

#[derive(Debug, Clone)]
pub struct AhcpSignatureParts {
    pub scheme: String,
    pub version: String,
    pub key_id: String,
    pub sig_b64: String,
}

/// Build the canonical message bytes that are signed / verified.
pub fn canonical_message(package_id: &str, version: &str, digests_sha256_hex: &str) -> Vec<u8> {
    format!(
        "AGPK-AHCP-v1\nid={package_id}\nversion={version}\ndigests_sha256={digests_sha256_hex}\n"
    )
    .into_bytes()
}

pub fn sha256_hex_bytes(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    format!("{:x}", h.finalize())
}

pub fn digests_file_sha256(dir: &Path) -> Result<String, AgpkError> {
    let path = dir.join("DIGESTS");
    let raw = fs::read(&path).map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::InvalidPackage,
            format!("read DIGESTS for AHCP sign: {e}"),
        )
    })?;
    Ok(sha256_hex_bytes(&raw))
}

pub fn parse_signature(sig: &str) -> Result<AhcpSignatureParts, AgpkError> {
    let sig = sig.trim();
    let parts: Vec<&str> = sig.splitn(4, ':').collect();
    if parts.len() != 4 || parts[0] != "ed25519" {
        return Err(AgpkError::new(
            AgpkErrorCode::InvalidPackage,
            format!("ahcp.signature must be ed25519:v1:<key_id>:<b64> (got {sig:?})"),
        ));
    }
    Ok(AhcpSignatureParts {
        scheme: parts[0].into(),
        version: parts[1].into(),
        key_id: parts[2].into(),
        sig_b64: parts[3].into(),
    })
}

fn verifying_key_for(key_id: &str) -> Result<VerifyingKey, AgpkError> {
    let b64 = if key_id == OFFICIAL_KEY_ID {
        OFFICIAL_PUB_B64
    } else if key_id == DEV_SAMPLE_KEY_ID {
        let sk = SigningKey::from_bytes(&DEV_SAMPLE_SEED);
        let pk = sk.verifying_key();
        // encode on the fly
        return Ok(pk);
    } else {
        return Err(AgpkError::new(
            AgpkErrorCode::VerifyFailed,
            format!("unknown AHCP key_id: {key_id}"),
        ));
    };
    let bytes = B64.decode(b64.trim()).map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::VerifyFailed,
            format!("decode AHCP public key: {e}"),
        )
    })?;
    if bytes.len() != 32 {
        return Err(AgpkError::new(
            AgpkErrorCode::VerifyFailed,
            format!("AHCP public key must be 32 bytes, got {}", bytes.len()),
        ));
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&bytes);
    VerifyingKey::from_bytes(&arr).map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::VerifyFailed,
            format!("invalid AHCP public key: {e}"),
        )
    })
}

/// Verify package directory AHCP signature (requires DIGESTS + agpk.json).
pub fn verify_package_dir(
    dir: &Path,
    package_id: &str,
    version: &str,
    signature: &str,
) -> Result<(), AgpkError> {
    let parts = parse_signature(signature)?;
    if parts.version != "v1" {
        return Err(AgpkError::new(
            AgpkErrorCode::VerifyFailed,
            format!("unsupported AHCP signature version: {}", parts.version),
        ));
    }
    let digests_hex = digests_file_sha256(dir)?;
    let msg = canonical_message(package_id, version, &digests_hex);
    let vk = verifying_key_for(&parts.key_id)?;
    let sig_bytes = B64.decode(parts.sig_b64.trim()).map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::VerifyFailed,
            format!("decode AHCP signature: {e}"),
        )
    })?;
    if sig_bytes.len() != 64 {
        return Err(AgpkError::new(
            AgpkErrorCode::VerifyFailed,
            format!("AHCP signature must be 64 bytes, got {}", sig_bytes.len()),
        ));
    }
    let mut arr = [0u8; 64];
    arr.copy_from_slice(&sig_bytes);
    let sig = Signature::from_bytes(&arr);
    vk.verify(&msg, &sig).map_err(|_| {
        AgpkError::new(
            AgpkErrorCode::VerifyFailed,
            format!(
                "AHCP signature verify failed (key_id={}, package_id={})",
                parts.key_id, package_id
            ),
        )
    })
}

/// Sign using env `AGPK_AHCP_SIGNING_KEY_ED25519` (+ optional `AGPK_AHCP_KEY_ID`).
/// Returns the full `ed25519:v1:…` string (does not write files).
pub fn sign_message_with_env(
    package_id: &str,
    version: &str,
    digests_sha256_hex: &str,
) -> Result<String, AgpkError> {
    let key_b64 = std::env::var("AGPK_AHCP_SIGNING_KEY_ED25519").map_err(|_| {
        AgpkError::new(
            AgpkErrorCode::Io,
            "AGPK_AHCP_SIGNING_KEY_ED25519 not set (load secrets/agpk_ahcp_signing_ed25519.env)",
        )
    })?;
    let key_id = std::env::var("AGPK_AHCP_KEY_ID").unwrap_or_else(|_| OFFICIAL_KEY_ID.to_string());
    let raw = B64.decode(key_b64.trim()).map_err(|e| {
        AgpkError::new(AgpkErrorCode::Io, format!("decode signing key: {e}"))
    })?;
    if raw.len() != 32 {
        return Err(AgpkError::new(
            AgpkErrorCode::Io,
            format!("signing key must be 32 bytes, got {}", raw.len()),
        ));
    }
    let mut seed = [0u8; 32];
    seed.copy_from_slice(&raw);
    let sk = SigningKey::from_bytes(&seed);
    let msg = canonical_message(package_id, version, digests_sha256_hex);
    let sig = sk.sign(&msg);
    let sig_b64 = B64.encode(sig.to_bytes());
    Ok(format!("ed25519:v1:{key_id}:{sig_b64}"))
}

/// Pack DIGESTS (excluding agpk.json) then sign and write `ahcp.signed` + `ahcp.signature`.
pub fn sign_package_dir(dir: &Path) -> Result<String, AgpkError> {
    // DIGESTS first without signature field mutation: write digests, then sign, then patch agpk.json.
    super::pack::write_digests(dir)?;
    let raw = fs::read_to_string(dir.join("agpk.json")).map_err(|e| {
        AgpkError::new(AgpkErrorCode::InvalidPackage, format!("read agpk.json: {e}"))
    })?;
    let mut val: serde_json::Value = serde_json::from_str(&raw).map_err(|e| {
        AgpkError::new(AgpkErrorCode::InvalidPackage, format!("agpk.json: {e}"))
    })?;
    let package_id = val
        .get("id")
        .and_then(|x| x.as_str())
        .ok_or_else(|| AgpkError::new(AgpkErrorCode::InvalidPackage, "agpk.json missing id"))?
        .to_string();
    let version = val
        .get("version")
        .and_then(|x| x.as_str())
        .ok_or_else(|| AgpkError::new(AgpkErrorCode::InvalidPackage, "agpk.json missing version"))?
        .to_string();
    let digests_hex = digests_file_sha256(dir)?;
    let signature = sign_message_with_env(&package_id, &version, &digests_hex)?;
    if val.get("ahcp").is_none() {
        val["ahcp"] = serde_json::json!({});
    }
    val["ahcp"]["signed"] = serde_json::json!(true);
    val["ahcp"]["signature"] = serde_json::json!(signature);
    if val["ahcp"].get("badge").is_none() {
        val["ahcp"]["badge"] = serde_json::json!("full");
    }
    fs::write(
        dir.join("agpk.json"),
        serde_json::to_string_pretty(&val).unwrap() + "\n",
    )
    .map_err(|e| AgpkError::new(AgpkErrorCode::Io, format!("write agpk.json: {e}")))?;
    // Re-verify
    verify_package_dir(dir, &package_id, &version, &signature)?;
    Ok(signature)
}

/// Sign with embedded dev sample key (scaffold / unit tests only).
pub fn sign_with_dev_sample(package_id: &str, version: &str, digests_sha256_hex: &str) -> String {
    let sk = SigningKey::from_bytes(&DEV_SAMPLE_SEED);
    let msg = canonical_message(package_id, version, digests_sha256_hex);
    let sig = sk.sign(&msg);
    format!(
        "ed25519:v1:{}:{}",
        DEV_SAMPLE_KEY_ID,
        B64.encode(sig.to_bytes())
    )
}

/// True if key_id is AgentNet official production key.
pub fn is_official_key_id(key_id: &str) -> bool {
    key_id == OFFICIAL_KEY_ID
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn roundtrip_dev_sample() {
        let dig = "a".repeat(64);
        let sig = sign_with_dev_sample("demo.pkg", "1.0.0", &dig);
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("DIGESTS"), b"deadbeef  payload/hello.txt\n").unwrap();
        // wrong digests hash → fail
        let dig_real = digests_file_sha256(dir.path()).unwrap();
        let sig2 = sign_with_dev_sample("demo.pkg", "1.0.0", &dig_real);
        verify_package_dir(dir.path(), "demo.pkg", "1.0.0", &sig2).unwrap();
        assert!(verify_package_dir(dir.path(), "demo.pkg", "1.0.0", &sig).is_err());
    }
}
