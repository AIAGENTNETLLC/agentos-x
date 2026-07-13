//! AGPK pack / validate — public package standard tooling (Spec §7.4).

use super::types::{
    AgpkError, AgpkErrorCode, AgpkManifest, AGPK_FORMAT_VERSION,
};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Required files inside an AGPK package directory.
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

/// Validate a package directory against AGPK v1 minimal deliverables.
pub fn validate_package_dir(dir: &Path) -> Result<ValidateReport, AgpkError> {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    for name in REQUIRED_FILES {
        if !dir.join(name).is_file() {
            errors.push(format!("missing required file: {name}"));
        }
    }
    let payload = dir.join("payload");
    if !payload.exists() {
        errors.push("missing required path: payload/ (or payload archive)".into());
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
            errors.push(format!(
                "unsupported agpk_version {} (expected {AGPK_FORMAT_VERSION})",
                m.agpk_version
            ));
        }
        if m.id.trim().is_empty() {
            errors.push("agpk.json id is empty".into());
        }
        if m.version.trim().is_empty() {
            errors.push("agpk.json version is empty".into());
        }
        if m.source_class != "agent_package" && m.source_class != "preinstall" {
            errors.push(format!(
                "source_class {} not in {{agent_package, preinstall}}",
                m.source_class
            ));
        }
        if m.ahcp.signed {
            if m.ahcp.signature.as_ref().map(|s| s.is_empty()).unwrap_or(true) {
                warnings.push("ahcp.signed=true but ahcp.signature empty".into());
            }
            if let Some(surface) = &m.ahcp.surface {
                if !dir.join(surface).is_file() {
                    errors.push(format!("ahcp.surface file missing: {surface}"));
                }
            }
            if m.ahcp.badge.as_deref() == Some("full") && m.ahcp.surface.is_none() {
                errors.push("badge=full requires ahcp.surface".into());
            }
        }
    }

    // DIGESTS integrity
    if dir.join("DIGESTS").is_file() {
        match verify_digests(dir) {
            Ok(()) => {}
            Err(e) => errors.push(format!("DIGESTS: {e}")),
        }
    }

    // A0 C1: agent command face + usage guidance required for agent_package
    if manifest
        .as_ref()
        .map(|m| m.source_class == "agent_package")
        .unwrap_or(true)
    {
        let ac = dir.join("agent-commands.json");
        if !ac.is_file() {
            errors.push("missing required file: agent-commands.json (agent command face)".into());
        } else {
            match fs::read_to_string(&ac) {
                Ok(raw) => match serde_json::from_str::<serde_json::Value>(&raw) {
                    Ok(v) => {
                        let cmds = v
                            .get("commands")
                            .and_then(|c| c.as_array())
                            .cloned()
                            .unwrap_or_default();
                        let n = cmds
                            .iter()
                            .filter(|c| {
                                c.get("id")
                                    .and_then(|x| x.as_str())
                                    .map(|s| !s.is_empty())
                                    .unwrap_or(false)
                                    || c.as_str().map(|s| !s.is_empty()).unwrap_or(false)
                            })
                            .count();
                        if n == 0 {
                            errors.push(
                                "agent-commands.json has no commands with non-empty id".into(),
                            );
                        }
                    }
                    Err(e) => errors.push(format!("agent-commands.json invalid JSON: {e}")),
                },
                Err(e) => errors.push(format!("agent-commands.json unreadable: {e}")),
            }
        }
        let has_usage = [
            "AGENT_CAPABILITIES.md",
            "USAGE.md",
            "USAGE.txt",
            "docs/USAGE.md",
            "docs/AGENT_CAPABILITIES.md",
        ]
        .iter()
        .any(|n| dir.join(n).is_file());
        if !has_usage {
            errors.push(
                "missing usage guidance (AGENT_CAPABILITIES.md or USAGE.md required)".into(),
            );
        }
    }

    let ahcp_signed = manifest.as_ref().map(|m| m.ahcp.signed).unwrap_or(false);
    Ok(ValidateReport {
        ok: errors.is_empty(),
        package_id: manifest.as_ref().map(|m| m.id.clone()),
        version: manifest.as_ref().map(|m| m.version.clone()),
        ahcp_signed,
        errors,
        warnings,
    })
}

pub fn validate_package_path(path: &Path) -> Result<ValidateReport, AgpkError> {
    if path.is_dir() {
        return validate_package_dir(path);
    }
    Err(AgpkError::new(
        AgpkErrorCode::InvalidPackage,
        format!("package path must be a directory for v1: {}", path.display()),
    ))
}

pub fn load_manifest(dir: &Path) -> Result<AgpkManifest, AgpkError> {
    let path = dir.join("agpk.json");
    let raw = fs::read_to_string(&path).map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::InvalidPackage,
            format!("read agpk.json: {e}"),
        )
    })?;
    serde_json::from_str(&raw).map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::InvalidPackage,
            format!("parse agpk.json: {e}"),
        )
    })
}

/// Compute SHA-256 hex of a file.
pub fn sha256_file(path: &Path) -> Result<String, AgpkError> {
    let mut f = fs::File::open(path).map_err(|e| {
        AgpkError::new(AgpkErrorCode::Io, format!("open {}: {e}", path.display()))
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, format!("read: {e}")))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Write DIGESTS for agpk.json + all files under payload/.
pub fn write_digests(dir: &Path) -> Result<(), AgpkError> {
    let mut lines = Vec::new();
    let agpk = dir.join("agpk.json");
    if agpk.is_file() {
        lines.push(format!("{}  agpk.json", sha256_file(&agpk)?));
    }
    for name in ["INSTALL", "UNINSTALL", "surface.json"] {
        let p = dir.join(name);
        if p.is_file() {
            lines.push(format!("{}  {name}", sha256_file(&p)?));
        }
    }
    let payload = dir.join("payload");
    if payload.is_dir() {
        collect_digests_walk(&payload, dir, &mut lines)?;
    } else if payload.is_file() {
        lines.push(format!("{}  payload", sha256_file(&payload)?));
    }
    lines.sort();
    fs::write(dir.join("DIGESTS"), lines.join("\n") + "\n").map_err(|e| {
        AgpkError::new(AgpkErrorCode::Io, format!("write DIGESTS: {e}"))
    })
}

fn collect_digests_walk(cur: &Path, root: &Path, out: &mut Vec<String>) -> Result<(), AgpkError> {
    let entries = fs::read_dir(cur).map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::Io,
            format!("read_dir {}: {e}", cur.display()),
        )
    })?;
    for ent in entries {
        let ent = ent.map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
        let path = ent.path();
        if path.is_dir() {
            collect_digests_walk(&path, root, out)?;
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

fn verify_digests(dir: &Path) -> Result<(), String> {
    let text = fs::read_to_string(dir.join("DIGESTS")).map_err(|e| e.to_string())?;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let expect = parts.next().ok_or_else(|| "empty digest line".to_string())?;
        let rel = parts.next().ok_or_else(|| format!("bad DIGESTS line: {line}"))?;
        let path = dir.join(rel);
        if !path.is_file() {
            return Err(format!("missing file for digest: {rel}"));
        }
        let got = sha256_file(&path).map_err(|e| e.to_string())?;
        if got != expect {
            return Err(format!("digest mismatch for {rel}"));
        }
    }
    Ok(())
}

/// Scaffold + seal a package directory (writes DIGESTS if missing).
pub fn pack_dir(dir: &Path) -> Result<ValidateReport, AgpkError> {
    if !dir.join("agpk.json").is_file() {
        return Err(AgpkError::new(
            AgpkErrorCode::InvalidPackage,
            "pack requires agpk.json",
        ));
    }
    for name in ["INSTALL", "UNINSTALL"] {
        let p = dir.join(name);
        if !p.exists() {
            fs::write(&p, format!("# AGPK {name} — declare steps or CLI entry\n")).map_err(
                |e| AgpkError::new(AgpkErrorCode::Io, format!("write {name}: {e}")),
            )?;
        }
    }
    if !dir.join("payload").exists() {
        fs::create_dir_all(dir.join("payload")).map_err(|e| {
            AgpkError::new(AgpkErrorCode::Io, format!("mkdir payload: {e}"))
        })?;
    }
    write_digests(dir)?;
    let report = validate_package_dir(dir)?;
    if !report.ok {
        return Err(AgpkError::new(
            AgpkErrorCode::InvalidPackage,
            format!("pack validate failed: {}", report.errors.join("; ")),
        ));
    }
    Ok(report)
}

/// Create a minimal sample package for tests / demos.
pub fn scaffold_sample(dir: &Path, id: &str, name: &str, version: &str, signed: bool) -> Result<PathBuf, AgpkError> {
    fs::create_dir_all(dir.join("payload")).map_err(|e| {
        AgpkError::new(AgpkErrorCode::Io, format!("mkdir: {e}"))
    })?;
    let manifest = serde_json::json!({
        "agpk_version": AGPK_FORMAT_VERSION,
        "id": id,
        "name": name,
        "version": version,
        "os": ["agentos-x-desktop", "agentos-x-server"],
        "arch": ["x86_64", "aarch64"],
        "vendor": { "name": "Sample Vendor", "url": "https://www.aiagentnet.cloud" },
        "source_class": "agent_package",
        "ahcp": {
            "signed": signed,
            "surface": if signed { serde_json::Value::String("surface.json".into()) } else { serde_json::Value::Null },
            "badge": if signed { "partial" } else { "none" },
            "signature": if signed { serde_json::Value::String("sample-dev-signature".into()) } else { serde_json::Value::Null }
        },
        "lifecycle": {
            "install": { "method": "cli", "entry": ["sh", "-c", "cp -R payload/* \"$AGPK_INSTALL_ROOT/\""] },
            "uninstall": { "method": "cli", "entry": ["sh", "-c", "rm -rf \"$AGPK_INSTALL_ROOT\""] },
            "verify": { "method": "cli", "entry": ["sh", "-c", "test -d \"$AGPK_INSTALL_ROOT\""] }
        },
        "cli": { "apt_style": true, "provides": [id] },
        "depends": [],
        "conflicts": [],
        "description": "AGPK sample package"
    });
    fs::write(
        dir.join("agpk.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
    fs::write(dir.join("payload").join("hello.txt"), b"hello from agpk\n")
        .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
    fs::write(
        dir.join("INSTALL"),
        "#!/bin/sh\nset -e\nmkdir -p \"$AGPK_INSTALL_ROOT\"\ncp -R payload/* \"$AGPK_INSTALL_ROOT/\"\n",
    )
    .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
    fs::write(
        dir.join("UNINSTALL"),
        "#!/bin/sh\nset -e\nrm -rf \"$AGPK_INSTALL_ROOT\"\n",
    )
    .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
    // payload agent scripts for process driver invoke (C4)
    fs::write(
        dir.join("payload").join("run.sh"),
        "#!/bin/sh\necho \"agpk_run_ok package_id_placeholder\"\n",
    )
    .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
    fs::write(
        dir.join("payload").join("status.sh"),
        "#!/bin/sh\necho \"agpk_status_ok\"\n",
    )
    .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
    // rewrite placeholder after we know id — written again below with real id
    let run_body = format!("#!/bin/sh\necho \"agpk_run_ok {id}\"\n");
    let status_body = format!("#!/bin/sh\necho \"agpk_status_ok {id}\"\n");
    fs::write(dir.join("payload").join("run.sh"), run_body.as_bytes())
        .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
    fs::write(dir.join("payload").join("status.sh"), status_body.as_bytes())
        .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;

    // A0 C1+C4: command face with entry argv for process driver
    let cmds = serde_json::json!({
        "schema": "agpk.agent-commands.v1",
        "package_id": id,
        "version": version,
        "driver": { "kind": "process", "description": "sample package command face — invoke via agpk.invoke" },
        "commands": [
            {
                "id": format!("{id}.run"),
                "title": "Primary sample action",
                "group": "core",
                "risk": "low",
                "entry": ["sh", "run.sh"]
            },
            {
                "id": format!("{id}.status"),
                "title": "Status probe",
                "group": "core",
                "risk": "low",
                "entry": ["sh", "status.sh"]
            }
        ]
    });
    fs::write(
        dir.join("agent-commands.json"),
        serde_json::to_string_pretty(&cmds).unwrap(),
    )
    .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
    fs::write(
        dir.join("AGENT_CAPABILITIES.md"),
        format!(
            "# Agent capabilities — {name}\n\nAfter install:\n1. `agpk.list_commands` / tool `agpk.list_commands`\n2. `agpk.invoke` with `{id}.run` or `{id}.status`\n\nHuman review via projection.* if needed.\n"
        ),
    )
    .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
    if signed {
        fs::write(
            dir.join("surface.json"),
            format!(
                r#"{{"ahcp_version":"1.0.0","badge":"partial","software":{{"name":"{id}","title":"{name}"}},"vendor":{{"name":"Sample"}},"features":[],"uncovered_features":[],"commands":[{{"id":"{id}.run","title":"Primary sample action","risk":"low"}}],"parity_tasks":[],"conformance":{{"schema_validated":true,"dispatch_aligned":false}}}}"#
            ),
        )
        .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
    }
    pack_dir(dir)?;
    Ok(dir.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn scaffold_and_validate_unsigned() {
        let dir = tempdir().unwrap();
        let pkg = dir.path().join("pkg");
        scaffold_sample(&pkg, "demo.hello", "Hello", "1.0.0", false).unwrap();
        let r = validate_package_dir(&pkg).unwrap();
        assert!(r.ok, "{:?}", r.errors);
        assert!(!r.ahcp_signed);
    }

    #[test]
    fn scaffold_signed_has_surface() {
        let dir = tempdir().unwrap();
        let pkg = dir.path().join("pkg");
        scaffold_sample(&pkg, "demo.signed", "Signed", "1.0.0", true).unwrap();
        let r = validate_package_dir(&pkg).unwrap();
        assert!(r.ok, "{:?}", r.errors);
        assert!(r.ahcp_signed);
    }
}
