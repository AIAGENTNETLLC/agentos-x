//! Channel manifest — AgentOS-extended `latest.json` with Ed25519 signing.
//!
//! [`ChannelManifest`] is the device-side entry point for an OTA release: it
//! carries the bundle URL, size, sha256, compatibility metadata, and an
//! Ed25519 signature over the manifest content (excluding `signature` and
//! `key_id`).
//!
//! Verification chain (mirrors `product_agentx::ota_verify` patterns):
//! 1. [`ChannelManifest::verify_signature`] — Ed25519 `verify_strict` over the
//!    canonical JSON payload (all fields except `signature` / `key_id`).
//! 2. [`ChannelManifest::verify_downgrade`] — `ota_ver` must be ≥ current.
//! 3. [`ChannelManifest::verify_bundle_hash`] — `bundle_sha256` must match the
//!    actual downloaded artifact hash.
//! 4. [`ChannelManifest::is_compatible`] — edition / arch / hardware_class match.

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::error::{UpdateError, UpdateErrorCode};
use crate::schema::bundle::ChannelCapability;
use crate::schema::composition::{Arch, Edition};

/// Channel manifest (AgentOS-extended `latest.json`).
///
/// The `signature` field is a standard base64-encoded 64-byte Ed25519
/// signature over the canonical JSON serialization of **all other fields
/// except `signature` and `key_id`**. The `key_id` identifies which trusted
/// public key should verify the signature (callers resolve `key_id` → public
/// key from the device trust store before calling [`verify_signature`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelManifest {
    pub ota_ver: u32,
    pub edition: Edition,
    pub arch: Arch,
    pub hardware_class: String,
    pub channel_capability: ChannelCapability,
    pub edition_from: Option<Edition>,
    pub edition_to: Option<Edition>,
    pub transition: bool,
    pub bundle_url: String,
    pub bundle_size: u64,
    pub bundle_sha256: String,
    pub data_schema_from: u32,
    pub data_schema_to: u32,
    pub min_bootloader_version: String,
    pub release_notes: String,
    pub force_update: bool,
    pub optional_update: bool,
    pub published_at: String,
    /// Standard base64 Ed25519 signature over the canonical JSON of all fields
    /// above (excluding `signature` and `key_id`).
    pub signature: String,
    /// Identifier of the signing key (callers map this to a trusted public key).
    pub key_id: String,
}

/// Serialization view that excludes `signature` and `key_id` — this is the
/// canonical payload that the Ed25519 signature covers.
///
/// Field order mirrors [`ChannelManifest`] declaration order for deterministic
/// serialization (compact JSON via `serde_json`).
#[derive(Serialize)]
struct ChannelManifestContent<'a> {
    ota_ver: &'a u32,
    edition: &'a Edition,
    arch: &'a Arch,
    hardware_class: &'a String,
    channel_capability: &'a ChannelCapability,
    edition_from: &'a Option<Edition>,
    edition_to: &'a Option<Edition>,
    transition: &'a bool,
    bundle_url: &'a String,
    bundle_size: &'a u64,
    bundle_sha256: &'a String,
    data_schema_from: &'a u32,
    data_schema_to: &'a u32,
    min_bootloader_version: &'a String,
    release_notes: &'a String,
    force_update: &'a bool,
    optional_update: &'a bool,
    published_at: &'a String,
}

impl ChannelManifest {
    /// Serialize the manifest content (excluding `signature` and `key_id`) to
    /// canonical compact JSON bytes. This is the payload the signature covers.
    fn signed_bytes(&self) -> Result<Vec<u8>, UpdateError> {
        let content = ChannelManifestContent {
            ota_ver: &self.ota_ver,
            edition: &self.edition,
            arch: &self.arch,
            hardware_class: &self.hardware_class,
            channel_capability: &self.channel_capability,
            edition_from: &self.edition_from,
            edition_to: &self.edition_to,
            transition: &self.transition,
            bundle_url: &self.bundle_url,
            bundle_size: &self.bundle_size,
            bundle_sha256: &self.bundle_sha256,
            data_schema_from: &self.data_schema_from,
            data_schema_to: &self.data_schema_to,
            min_bootloader_version: &self.min_bootloader_version,
            release_notes: &self.release_notes,
            force_update: &self.force_update,
            optional_update: &self.optional_update,
            published_at: &self.published_at,
        };
        serde_json::to_vec(&content).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::ChannelManifestSignatureInvalid,
                format!("manifest serialization failed: {e}"),
            )
        })
    }

    /// Verify the Ed25519 signature over the manifest content.
    ///
    /// `public_key` must be the raw 32-byte Ed25519 verifying key. The
    /// `signature` field is decoded from standard base64. Uses
    /// `verify_strict` (rejects non-canonical S / small-order points).
    ///
    /// Returns `Ok(())` on success, or
    /// [`ChannelManifestSignatureInvalid`](UpdateErrorCode::ChannelManifestSignatureInvalid)
    /// on any failure (bad base64, wrong length, invalid key, signature
    /// mismatch).
    pub fn verify_signature(&self, public_key: &[u8]) -> Result<(), UpdateError> {
        // Decode signature from standard base64.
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
                format!("signature not 64 bytes: {} bytes", sig_bytes.len()),
            )
        })?;
        let signature = ed25519_dalek::Signature::from_bytes(&sig_arr);

        // Build verifying key from raw 32-byte public key.
        let pk_arr: [u8; 32] = public_key.try_into().map_err(|_| {
            UpdateError::new(
                UpdateErrorCode::ChannelManifestSignatureInvalid,
                format!("public key not 32 bytes: {} bytes", public_key.len()),
            )
        })?;
        let vk = ed25519_dalek::VerifyingKey::from_bytes(&pk_arr).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::ChannelManifestSignatureInvalid,
                format!("invalid Ed25519 public key: {e}"),
            )
        })?;

        let canonical = self.signed_bytes()?;
        vk.verify_strict(&canonical, &signature).map_err(|_| {
            UpdateError::new(
                UpdateErrorCode::ChannelManifestSignatureInvalid,
                "Ed25519 signature verification failed".to_string(),
            )
        })
    }

    /// Reject downgrade: `self.ota_ver` must be ≥ `current_ota_ver`.
    ///
    /// Returns [`DowngradeRejected`](UpdateErrorCode::DowngradeRejected) if the
    /// manifest's `ota_ver` is lower than the current installed version.
    pub fn verify_downgrade(&self, current_ota_ver: u32) -> Result<(), UpdateError> {
        if self.ota_ver < current_ota_ver {
            return Err(UpdateError::new(
                UpdateErrorCode::DowngradeRejected,
                format!(
                    "ota_ver {} < current {} (downgrade rejected)",
                    self.ota_ver, current_ota_ver
                ),
            ));
        }
        Ok(())
    }

    /// Verify that the actual bundle sha256 matches `self.bundle_sha256`.
    ///
    /// Both values may be either bare 64-hex or `sha256:<hex>` form; comparison
    /// is case-insensitive after normalizing the prefix.
    ///
    /// Returns [`DownloadChecksumMismatch`](UpdateErrorCode::DownloadChecksumMismatch)
    /// on mismatch.
    pub fn verify_bundle_hash(&self, actual_sha256: &str) -> Result<(), UpdateError> {
        if normalize_sha256(&self.bundle_sha256) == normalize_sha256(actual_sha256) {
            Ok(())
        } else {
            Err(UpdateError::new(
                UpdateErrorCode::DownloadChecksumMismatch,
                format!(
                    "bundle sha256 mismatch: expected {}, got {}",
                    self.bundle_sha256, actual_sha256
                ),
            ))
        }
    }

    /// Check whether the manifest targets the given edition / arch /
    /// hardware_class.
    ///
    /// For **non-transition** bundles, this is a direct equality check on
    /// `edition` / `arch` / `hardware_class`.
    ///
    /// For **transition** bundles (`transition == true`), `self.edition` is
    /// the *target* edition (which differs from the device's current
    /// edition by design), so the check is:
    /// - `arch` and `hardware_class` still match directly;
    /// - `edition_from` MUST equal the device's current `edition`;
    /// - `edition_to` MUST be present and is the target edition;
    /// - the `(edition_from, edition_to)` pair MUST be in
    ///   [`crate::edition_transition::ALLOWED_TRANSITIONS`].
    pub fn is_compatible(&self, edition: &Edition, arch: &Arch, hardware_class: &str) -> bool {
        if self.arch != *arch || self.hardware_class != hardware_class {
            return false;
        }
        if self.transition {
            // Edition-transition bundle: device edition == edition_from,
            // target edition == edition_to, and the pair must be allowed.
            let Some(from) = self.edition_from else {
                return false;
            };
            let Some(to) = self.edition_to else {
                return false;
            };
            if from != *edition {
                return false;
            }
            // `self.edition` is the bundle's target edition field — must
            // match `to` for an internally consistent manifest.
            if self.edition != to {
                return false;
            }
            crate::edition_transition::ALLOWED_TRANSITIONS.contains(&(from, to))
        } else {
            self.edition == *edition
        }
    }
}

/// Normalize a sha256 string for comparison: trim whitespace, strip an optional
/// `sha256:` prefix, and lowercase. Accepts both `sha256:<hex>` and bare `<hex>`.
pub(crate) fn normalize_sha256(s: &str) -> String {
    s.trim()
        .trim_start_matches("sha256:")
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use sha2::{Digest, Sha256};

    /// Deterministic test seed (32 bytes, test-only, not a real private key).
    const TEST_SEED: [u8; 32] = [7u8; 32];

    fn sample_manifest() -> ChannelManifest {
        ChannelManifest {
            ota_ver: 42,
            edition: Edition::Desktop,
            arch: Arch::Amd64,
            hardware_class: "generic".into(),
            channel_capability: ChannelCapability::Ab,
            edition_from: None,
            edition_to: None,
            transition: false,
            bundle_url: "https://releases.example/agentos/42.raucb".into(),
            bundle_size: 100_000_000,
            bundle_sha256: "a".repeat(64),
            data_schema_from: 2,
            data_schema_to: 3,
            min_bootloader_version: "1.0.0".into(),
            release_notes: "test release".into(),
            force_update: false,
            optional_update: false,
            published_at: "2026-07-22T00:00:00Z".into(),
            signature: String::new(),
            key_id: "test-key-1".into(),
        }
    }

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    /// Sign a manifest with the test signing key and return the raw 32-byte
    /// public key for verification.
    fn sign_manifest(manifest: &mut ChannelManifest) -> [u8; 32] {
        let sk = SigningKey::from_bytes(&TEST_SEED);
        let vk = sk.verifying_key();
        let canonical = manifest.signed_bytes().unwrap();
        let sig = sk.sign(&canonical);
        manifest.signature = b64(&sig.to_bytes());
        vk.to_bytes()
    }

    #[test]
    fn test_verify_signature_valid() {
        let mut m = sample_manifest();
        let pk = sign_manifest(&mut m);
        m.verify_signature(&pk).expect("self-signed manifest should verify");
    }

    #[test]
    fn test_verify_signature_invalid() {
        let mut m = sample_manifest();
        let pk = sign_manifest(&mut m);
        // Tamper with a field after signing → canonical changes → verify fails.
        m.ota_ver = 99;
        let err = m.verify_signature(&pk).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::ChannelManifestSignatureInvalid);
    }

    #[test]
    fn test_verify_signature_wrong_key() {
        let mut m = sample_manifest();
        let _pk = sign_manifest(&mut m);
        // Use a different key pair's public key.
        let other_sk = SigningKey::from_bytes(&[42u8; 32]);
        let wrong_pk = other_sk.verifying_key().to_bytes();
        let err = m.verify_signature(&wrong_pk).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::ChannelManifestSignatureInvalid);
    }

    #[test]
    fn test_verify_signature_bad_base64() {
        let mut m = sample_manifest();
        m.signature = "!!!not valid base64!!!".into();
        let pk = SigningKey::from_bytes(&TEST_SEED).verifying_key().to_bytes();
        let err = m.verify_signature(&pk).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::ChannelManifestSignatureInvalid);
    }

    #[test]
    fn test_verify_signature_wrong_length() {
        let mut m = sample_manifest();
        m.signature = b64(&[0u8; 10]); // not 64 bytes
        let pk = SigningKey::from_bytes(&TEST_SEED).verifying_key().to_bytes();
        let err = m.verify_signature(&pk).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::ChannelManifestSignatureInvalid);
    }

    #[test]
    fn test_verify_signature_bad_pubkey_length() {
        let mut m = sample_manifest();
        let _pk = sign_manifest(&mut m);
        let err = m.verify_signature(&[0u8; 10]).unwrap_err(); // not 32 bytes
        assert_eq!(err.code, UpdateErrorCode::ChannelManifestSignatureInvalid);
    }

    #[test]
    fn test_downgrade_rejected() {
        let m = sample_manifest(); // ota_ver = 42
        // Equal version — allowed (not a downgrade).
        m.verify_downgrade(42).expect("equal version is not a downgrade");
        // Higher current — downgrade.
        let err = m.verify_downgrade(43).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::DowngradeRejected);
        // Lower current — upgrade, allowed.
        m.verify_downgrade(41).expect("lower current is an upgrade");
    }

    #[test]
    fn test_verify_bundle_hash_match() {
        let data = b"bundle bytes for sha256 testing";
        let hash = format!("sha256:{}", hex::encode(Sha256::digest(data)));
        let mut m = sample_manifest();
        m.bundle_sha256 = hash.clone();
        m.verify_bundle_hash(&hash).expect("matching hash should pass");
        // Also accept bare hex (no prefix).
        let bare = hex::encode(Sha256::digest(data));
        m.verify_bundle_hash(&bare).expect("bare hex should also match");
    }

    #[test]
    fn test_verify_bundle_hash_mismatch() {
        let mut m = sample_manifest();
        m.bundle_sha256 = "sha256:aaa".into();
        let err = m.verify_bundle_hash("sha256:bbb").unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::DownloadChecksumMismatch);
    }

    #[test]
    fn test_is_compatible() {
        let m = sample_manifest(); // Desktop / Amd64 / "generic"
        assert!(m.is_compatible(&Edition::Desktop, &Arch::Amd64, "generic"));
        assert!(!m.is_compatible(&Edition::Server, &Arch::Amd64, "generic"));
        assert!(!m.is_compatible(&Edition::Desktop, &Arch::Arm64, "generic"));
        assert!(!m.is_compatible(&Edition::Desktop, &Arch::Amd64, "rpi5"));
    }

    #[test]
    fn test_manifest_serde_roundtrip() {
        let mut m = sample_manifest();
        let _pk = sign_manifest(&mut m);
        let json = serde_json::to_string(&m).unwrap();
        let back: ChannelManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(back.ota_ver, m.ota_ver);
        assert_eq!(back.edition, m.edition);
        assert_eq!(back.signature, m.signature);
        assert_eq!(back.key_id, m.key_id);
        // Round-tripped manifest should still verify.
        back.verify_signature(&_pk).expect("roundtrip manifest should verify");
    }

    #[test]
    fn test_signed_bytes_exclude_signature_and_key_id() {
        let mut m = sample_manifest();
        m.signature = "SIGNATURE_VALUE".into();
        m.key_id = "KEY_ID_VALUE".into();
        let bytes = m.signed_bytes().unwrap();
        let json = String::from_utf8(bytes).unwrap();
        assert!(!json.contains("signature"));
        assert!(!json.contains("key_id"));
        assert!(!json.contains("SIGNATURE_VALUE"));
        assert!(!json.contains("KEY_ID_VALUE"));
        // But it should contain other fields.
        assert!(json.contains("ota_ver"));
        assert!(json.contains("bundle_url"));
    }

    // ── SubTask 17.5: transition bundle compatibility (2 tests) ──────────────

    #[test]
    fn test_is_compatible_transition_bundle_server_to_desktop() {
        // Device is currently Server; transition bundle targets Desktop.
        let mut m = sample_manifest();
        m.transition = true;
        m.edition = Edition::Desktop; // target
        m.edition_from = Some(Edition::Server);
        m.edition_to = Some(Edition::Desktop);
        // Device is Server / Amd64 / "generic" → compatible.
        assert!(m.is_compatible(&Edition::Server, &Arch::Amd64, "generic"));
        // Device is Desktop / Amd64 / "generic" → incompatible (edition_from mismatch).
        assert!(!m.is_compatible(&Edition::Desktop, &Arch::Amd64, "generic"));
        // Wrong arch → incompatible.
        assert!(!m.is_compatible(&Edition::Server, &Arch::Arm64, "generic"));
        // Wrong hardware_class → incompatible.
        assert!(!m.is_compatible(&Edition::Server, &Arch::Amd64, "rpi5"));
        // Desktop → Server (reverse direction) is NOT in ALLOWED_TRANSITIONS.
        m.edition = Edition::Server;
        m.edition_from = Some(Edition::Desktop);
        m.edition_to = Some(Edition::Server);
        assert!(!m.is_compatible(&Edition::Desktop, &Arch::Amd64, "generic"));
    }

    #[test]
    fn test_is_compatible_non_transition_bundle_unaffected() {
        // Non-transition bundle (transition=false): device edition must equal
        // manifest edition (the original logic).
        let m = sample_manifest(); // edition=Desktop, transition=false
        assert!(m.is_compatible(&Edition::Desktop, &Arch::Amd64, "generic"));
        assert!(!m.is_compatible(&Edition::Server, &Arch::Amd64, "generic"));
        // Even if device edition matches some transition field, the non-transition
        // path does not consult edition_from / edition_to.
        let mut m2 = sample_manifest();
        m2.edition = Edition::Server;
        m2.edition_from = Some(Edition::Desktop);
        m2.edition_to = Some(Edition::Server);
        m2.transition = false;
        // transition=false means manifest.edition (Server) must == device edition.
        assert!(m2.is_compatible(&Edition::Server, &Arch::Amd64, "generic"));
        assert!(!m2.is_compatible(&Edition::Desktop, &Arch::Amd64, "generic"));
    }
}
