use crate::error::{AgpkSdkError, Result};
use crate::types::{AgpkManifest, AGPK_FORMAT_VERSION};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::Path;

pub const REQUIRED_FILES: &[&str] = &["agpk.json", "DIGESTS", "INSTALL", "UNINSTALL"];

#[derive(Debug, Clone, serde::Serialize)]
pub struct ValidateReport {
    pub ok: bool,
    pub package_id: Option<String>,
    pub version: Option<String>,
    pub ahcp_signed: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn validate_package(dir: &Path) -> Result<ValidateReport> {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    for name in REQUIRED_FILES {
        if !dir.join(name).is_file() {
            errors.push(format!("missing required file: {name}"));
        }
    }
    if !dir.join("payload").exists() {
        errors.push("missing required path: payload/".into());
    }
    let manifest = match load_manifest(dir) {
        Ok(m) => Some(m),
        Err(e) => {
            errors.push(format!("agpk.json: {e}"));
            None
        }
    };
    if let Some(ref m) = manifest {
        if m.agpk_version != AGPK_FORMAT_VERSION && !m.agpk_version.starts_with("1.") {
            errors.push(format!("unsupported agpk_version {}", m.agpk_version));
        }
        if m.id.trim().is_empty() {
            errors.push("id empty".into());
        }
        if m.source_class != "agent_package" && m.source_class != "preinstall" {
            errors.push(format!("bad source_class {}", m.source_class));
        }
        if m.ahcp.signed {
            if m.ahcp.signature.as_ref().map(|s| s.is_empty()).unwrap_or(true) {
                warnings.push("ahcp.signed=true but signature empty".into());
            }
            if let Some(s) = &m.ahcp.surface {
                if !dir.join(s).is_file() {
                    errors.push(format!("missing surface file: {s}"));
                }
            }
            if m.ahcp.badge.as_deref() == Some("full") && m.ahcp.surface.is_none() {
                errors.push("badge=full requires surface".into());
            }
        }
    }
    if dir.join("DIGESTS").is_file() {
        if let Err(e) = verify_digests(dir) {
            errors.push(format!("DIGESTS: {e}"));
        }
    }
    Ok(ValidateReport {
        ok: errors.is_empty(),
        package_id: manifest.as_ref().map(|m| m.id.clone()),
        version: manifest.as_ref().map(|m| m.version.clone()),
        ahcp_signed: manifest.as_ref().map(|m| m.ahcp.signed).unwrap_or(false),
        errors,
        warnings,
    })
}

pub fn load_manifest(dir: &Path) -> Result<AgpkManifest> {
    let raw = fs::read_to_string(dir.join("agpk.json"))
        .map_err(|e| AgpkSdkError::Io(format!("read agpk.json: {e}")))?;
    serde_json::from_str(&raw).map_err(|e| AgpkSdkError::InvalidPackage(format!("parse: {e}")))
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f = fs::File::open(path).map_err(|e| AgpkSdkError::Io(e.to_string()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| AgpkSdkError::Io(e.to_string()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn write_digests(dir: &Path) -> Result<()> {
    let mut lines = Vec::new();
    for name in ["agpk.json", "INSTALL", "UNINSTALL", "surface.json"] {
        let p = dir.join(name);
        if p.is_file() {
            lines.push(format!("{}  {name}", sha256_file(&p)?));
        }
    }
    let payload = dir.join("payload");
    if payload.is_dir() {
        walk_digests(&payload, dir, &mut lines)?;
    }
    lines.sort();
    fs::write(dir.join("DIGESTS"), lines.join("\n") + "\n")
        .map_err(|e| AgpkSdkError::Io(e.to_string()))
}

fn walk_digests(cur: &Path, root: &Path, out: &mut Vec<String>) -> Result<()> {
    for ent in fs::read_dir(cur).map_err(|e| AgpkSdkError::Io(e.to_string()))? {
        let ent = ent.map_err(|e| AgpkSdkError::Io(e.to_string()))?;
        let path = ent.path();
        if path.is_dir() {
            walk_digests(&path, root, out)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push(format!("{}  {rel}", sha256_file(&path)?));
        }
    }
    Ok(())
}

fn verify_digests(dir: &Path) -> std::result::Result<(), String> {
    let text = fs::read_to_string(dir.join("DIGESTS")).map_err(|e| e.to_string())?;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let expect = parts.next().ok_or("empty digest line")?;
        let rel = parts.next().ok_or("bad DIGESTS line")?;
        let path = dir.join(rel);
        if !path.is_file() {
            return Err(format!("missing {rel}"));
        }
        let got = sha256_file(&path).map_err(|e| e.to_string())?;
        if got != expect {
            return Err(format!("mismatch {rel}"));
        }
    }
    Ok(())
}

/// Ensure INSTALL/UNINSTALL/payload, write DIGESTS, validate.
pub fn pack_package(dir: &Path) -> Result<ValidateReport> {
    if !dir.join("agpk.json").is_file() {
        return Err(AgpkSdkError::InvalidPackage("pack requires agpk.json".into()));
    }
    for name in ["INSTALL", "UNINSTALL"] {
        let p = dir.join(name);
        if !p.exists() {
            fs::write(&p, format!("# AGPK {name}\n"))
                .map_err(|e| AgpkSdkError::Io(e.to_string()))?;
        }
    }
    if !dir.join("payload").exists() {
        fs::create_dir_all(dir.join("payload")).map_err(|e| AgpkSdkError::Io(e.to_string()))?;
    }
    write_digests(dir)?;
    let report = validate_package(dir)?;
    if !report.ok {
        return Err(AgpkSdkError::ValidateFailed(report.errors.join("; ")));
    }
    Ok(report)
}
