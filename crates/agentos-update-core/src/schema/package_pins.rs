//! `package-pins.json` schema.
//!
//! Pins the exact versions and digests of every Debian/AGPK package included
//! in an AgentOS image. The `digest` field on [`PackagePins`] is
//! self-referential: it is the `sha256:` of the JSON content *excluding* the
//! digest field itself, computed by [`PackagePins::compute_digest`].

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{UpdateError, UpdateErrorCode};
use crate::schema::composition::{Arch, Edition};

/// Pinned package source location.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PackageSource {
    /// Forgejo package-pool object (`agentnet/package-pool` repo).
    ForgejoPool {
        repo: String,
        object_key: String,
    },
    /// Cloudflare R2 object.
    R2Object {
        bucket: String,
        key: String,
    },
}

/// A single pinned package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedPackage {
    pub name: String,
    pub version: String,
    pub source: PackageSource,
    /// `sha256:...` — digest of the package file itself.
    pub digest: String,
    pub arch: Arch,
    pub license: String,
}

/// Top-level `package-pins.json` structure.
///
/// The `digest` field is self-referential: it holds the `sha256:` of the JSON
/// representation of the other three fields (`edition`, `arch`, `packages`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackagePins {
    pub edition: Edition,
    pub arch: Arch,
    pub packages: Vec<PinnedPackage>,
    /// `sha256:...` of the JSON content (excluding this field).
    /// Computed by [`compute_digest`](Self::compute_digest).
    pub digest: String,
}

/// Private helper used to serialize [`PackagePins`] *without* the `digest`
/// field, so the digest can be computed over a stable, non-circular payload.
#[derive(Serialize)]
struct PackagePinsContent<'a> {
    edition: &'a Edition,
    arch: &'a Arch,
    packages: &'a [PinnedPackage],
}

impl PackagePins {
    /// Compute the `sha256:<hex>` digest of the JSON content (edition + arch +
    /// packages), excluding the `digest` field itself.
    ///
    /// The serialization is deterministic (compact JSON, struct-declaration
    /// field order), so the same logical content always yields the same hash.
    pub fn compute_digest(&self) -> String {
        let content = PackagePinsContent {
            edition: &self.edition,
            arch: &self.arch,
            packages: &self.packages,
        };
        let json = serde_json::to_string(&content).unwrap_or_default();
        let hash = Sha256::digest(json.as_bytes());
        format!("sha256:{}", hex_encode(&hash))
    }

    /// Verify that `self.digest` matches a freshly computed digest.
    pub fn verify_digest(&self) -> bool {
        self.digest == self.compute_digest()
    }

    /// Verify that a downloaded package's actual digest matches the pinned
    /// digest for `name`.
    ///
    /// Returns `Ok(())` on match, or an [`UpdateError`] with
    /// [`DownloadChecksumMismatch`](UpdateErrorCode::DownloadChecksumMismatch)
    /// on mismatch (or [`Unknown`](UpdateErrorCode::Unknown) if the package
    /// name is not found in the pins).
    pub fn verify_package(&self, name: &str, actual_digest: &str) -> Result<(), UpdateError> {
        match self.packages.iter().find(|p| p.name == name) {
            Some(pkg) if pkg.digest == actual_digest => Ok(()),
            Some(pkg) => Err(UpdateError::new(
                UpdateErrorCode::DownloadChecksumMismatch,
                format!(
                    "package '{}' digest mismatch: expected {}, got {}",
                    name, pkg.digest, actual_digest
                ),
            )),
            None => Err(UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("package '{}' not found in pins", name),
            )),
        }
    }
}

/// Lowercase-hex-encode a byte slice (avoids pulling in the `hex` crate).
fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_pins() -> PackagePins {
        PackagePins {
            edition: Edition::Desktop,
            arch: Arch::Amd64,
            packages: vec![PinnedPackage {
                name: "agentos-core".into(),
                version: "1.0.0".into(),
                source: PackageSource::ForgejoPool {
                    repo: "agentnet/package-pool".into(),
                    object_key: "agentos-core_1.0.0_amd64.deb".into(),
                },
                digest: "sha256:abc123".into(),
                arch: Arch::Amd64,
                license: "MIT".into(),
            }],
            digest: String::new(),
        }
    }

    #[test]
    fn digest_is_deterministic() {
        let pins = sample_pins();
        let d1 = pins.compute_digest();
        let d2 = pins.compute_digest();
        assert_eq!(d1, d2);
        assert!(d1.starts_with("sha256:"));
    }

    #[test]
    fn verify_digest_roundtrip() {
        let mut pins = sample_pins();
        pins.digest = pins.compute_digest();
        assert!(pins.verify_digest());
    }

    #[test]
    fn verify_digest_fails_on_tamper() {
        let mut pins = sample_pins();
        pins.digest = pins.compute_digest();
        // Tamper with a package version.
        pins.packages[0].version = "1.0.1".into();
        assert!(!pins.verify_digest());
    }

    #[test]
    fn verify_package_ok() {
        let pins = sample_pins();
        assert!(pins
            .verify_package("agentos-core", "sha256:abc123")
            .is_ok());
    }

    #[test]
    fn verify_package_mismatch() {
        let pins = sample_pins();
        let err = pins
            .verify_package("agentos-core", "sha256:wrong")
            .unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::DownloadChecksumMismatch);
    }

    #[test]
    fn verify_package_not_found() {
        let pins = sample_pins();
        let err = pins.verify_package("nonexistent", "sha256:x").unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::Unknown);
    }

    #[test]
    fn package_source_serde() {
        let src = PackageSource::R2Object {
            bucket: "ota-bucket".into(),
            key: "pkg.deb".into(),
        };
        let json = serde_json::to_string(&src).unwrap();
        assert!(json.contains(r#""type":"r2_object""#));
        assert!(json.contains(r#""bucket":"ota-bucket""#));
        let back: PackageSource = serde_json::from_str(&json).unwrap();
        assert_eq!(src, back);
    }
}
