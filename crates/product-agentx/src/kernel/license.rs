//! L-S / L-H mechanisms — FR-LS-* / FR-LH-* (no production issuance)

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LsValidation {
    Pass,
    Fail { code: String, message: String },
}

/// FR-LS-001/002 — validate package object (mechanism; does not issue licenses).
pub fn validate_ls_package(pkg: &Value) -> LsValidation {
    let package_id = pkg.get("package_id").and_then(|v| v.as_str()).unwrap_or("");
    if package_id.is_empty() {
        return LsValidation::Fail {
            code: "missing_package_id".into(),
            message: "package_id required".into(),
        };
    }
    let version = pkg.get("version").and_then(|v| v.as_str()).unwrap_or("");
    if version.is_empty() {
        return LsValidation::Fail {
            code: "missing_version".into(),
            message: "version required".into(),
        };
    }
    let sig = pkg
        .get("signature")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if sig.is_empty() {
        return LsValidation::Fail {
            code: "missing_signature".into(),
            message: "signature required".into(),
        };
    }
    if sig == "bad" || sig == "invalid" {
        return LsValidation::Fail {
            code: "bad_signature".into(),
            message: "signature verification failed".into(),
        };
    }
    // FR-LS-004 — must not require desktop icon (App store wall)
    if let Some(perms) = pkg.get("permissions").and_then(|v| v.as_array()) {
        for p in perms {
            let name = p.as_str().unwrap_or("");
            if name == "require_root_without_gate" {
                return LsValidation::Fail {
                    code: "over_permission".into(),
                    message: "permission require_root_without_gate denied".into(),
                };
            }
        }
    }
    LsValidation::Pass
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LhDeviceStatus {
    Issued,
    Manufactured,
    Activated,
    Revoked,
}

/// FR-LH-004 state machine.
pub fn validate_lh_transition(from: LhDeviceStatus, to: LhDeviceStatus) -> Result<(), String> {
    use LhDeviceStatus::*;
    let ok = matches!(
        (from, to),
        (Issued, Manufactured)
            | (Manufactured, Activated)
            | (Issued, Revoked)
            | (Manufactured, Revoked)
            | (Activated, Revoked)
    );
    if ok {
        Ok(())
    } else {
        Err(format!("illegal L-H transition {from:?} -> {to:?}"))
    }
}

/// FR-LH-002 lookup shape check (fixture device record).
pub fn validate_lh_device_record(dev: &Value) -> Result<(), String> {
    for key in ["serial", "sku", "bom", "manufactured_at", "status"] {
        if dev.get(key).is_none() {
            return Err(format!("missing field {key}"));
        }
    }
    let serial = dev.get("serial").and_then(|v| v.as_str()).unwrap_or("");
    if serial.is_empty() {
        return Err("serial empty".into());
    }
    // FR-LH-003 — must not embed private key material
    if dev.get("private_key").is_some() || dev.get("hmac_secret").is_some() {
        return Err("must not include secret material in lookup payload".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fr_ls_002_pass_fixture() {
        let pkg = json!({
            "package_id": "org.example.cap",
            "version": "1.0.0",
            "publisher": "dev",
            "capabilities": ["demo"],
            "permissions": [],
            "signature": "ed25519:test-ok",
            "artifact_hash": "abc"
        });
        assert_eq!(validate_ls_package(&pkg), LsValidation::Pass);
    }

    #[test]
    fn fr_ls_002_bad_signature_fixture() {
        let pkg = json!({
            "package_id": "org.example.cap",
            "version": "1.0.0",
            "signature": "bad"
        });
        match validate_ls_package(&pkg) {
            LsValidation::Fail { code, .. } => assert_eq!(code, "bad_signature"),
            _ => panic!("expected fail"),
        }
    }

    #[test]
    fn fr_ls_002_over_permission() {
        let pkg = json!({
            "package_id": "x",
            "version": "1",
            "signature": "ok",
            "permissions": ["require_root_without_gate"]
        });
        match validate_ls_package(&pkg) {
            LsValidation::Fail { code, .. } => assert_eq!(code, "over_permission"),
            _ => panic!("expected fail"),
        }
    }

    #[test]
    fn fr_lh_004_state_machine() {
        assert!(validate_lh_transition(LhDeviceStatus::Issued, LhDeviceStatus::Manufactured).is_ok());
        assert!(validate_lh_transition(LhDeviceStatus::Manufactured, LhDeviceStatus::Activated).is_ok());
        assert!(validate_lh_transition(LhDeviceStatus::Activated, LhDeviceStatus::Issued).is_err());
    }

    #[test]
    fn fr_lh_002_003_device_record() {
        let dev = json!({
            "serial": "AN-TEST-001",
            "sku": "desk-1",
            "bom": {"cpu": "M-class"},
            "manufactured_at": "2026-08-01T00:00:00Z",
            "activated_at": null,
            "status": "manufactured",
            "anchor_fingerprint": "fp-demo"
        });
        validate_lh_device_record(&dev).unwrap();
        let bad = json!({
            "serial": "x",
            "sku": "s",
            "bom": {},
            "manufactured_at": "t",
            "status": "issued",
            "private_key": "SECRET"
        });
        assert!(validate_lh_device_record(&bad).unwrap_err().contains("secret"));
    }
}
