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
            match m.ahcp.signature.as_ref().map(|s| s.as_str()) {
                None | Some("") => {
                    errors.push("ahcp.signed=true but ahcp.signature empty".into());
                }
                Some(sig) => {
                    if let Err(e) = super::ahcp_sign::verify_package_dir(dir, &m.id, &m.version, sig) {
                        errors.push(format!("ahcp signature: {e}"));
                    }
                }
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

    // package_kind / locale (2026-07-28 protocol)
    if let Some(ref m) = manifest {
        let kind = m.package_kind_or_core();
        match kind {
            "core" | "ui" | "adapter" => {}
            other => errors.push(format!(
                "package_kind {other:?} not in {{core, ui, adapter}}"
            )),
        }
        if kind == "ui" && m.depends.is_empty() {
            errors.push(
                "package_kind=ui requires non-empty depends (must depend on a core package)".into(),
            );
        }
        if let Some(loc) = &m.locale {
            let mode = loc.get("mode").and_then(|x| x.as_str()).unwrap_or("");
            match mode {
                "follow_system" | "package_fixed" | "agent_selectable" => {}
                "" => warnings.push("locale.mode missing".into()),
                other => errors.push(format!(
                    "locale.mode {other:?} not in {{follow_system, package_fixed, agent_selectable}}"
                )),
            }
            if mode == "package_fixed"
                && loc
                    .get("default")
                    .and_then(|x| x.as_str())
                    .map(|s| s.is_empty())
                    .unwrap_or(true)
            {
                errors.push("locale.mode=package_fixed requires locale.default".into());
            }
        } else if m.source_class == "agent_package" {
            warnings.push(
                "locale missing — recommend locale.mode=follow_system (do not force OS LANG)"
                    .into(),
            );
        }
    }

    // A0 C1 + IoT device_face: agent command face + usage guidance for agent_package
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
                        const ALLOWED: &[&str] = &[
                            "process",
                            "script",
                            "cli_scripts",
                            "package_declared",
                            "agentx_chrome_tools",
                            "agentx_builtin_family",
                            "agentx_edge_transport",
                            "edge_device",
                        ];
                        const PROCESS_LIKE: &[&str] = &[
                            "process",
                            "script",
                            "cli_scripts",
                            "package_declared",
                            "agentx_edge_transport",
                            "edge_device",
                        ];
                        const EDGE: &[&str] = &["agentx_edge_transport", "edge_device"];
                        let driver_kind = v
                            .get("driver")
                            .and_then(|d| d.get("kind"))
                            .and_then(|k| k.as_str())
                            .unwrap_or("process")
                            .to_ascii_lowercase();
                        if !ALLOWED.contains(&driver_kind.as_str()) {
                            errors.push(format!(
                                "driver.kind={driver_kind:?} not in allowed set"
                            ));
                        }
                        let process_like = PROCESS_LIKE.contains(&driver_kind.as_str());
                        let cmds = v
                            .get("commands")
                            .and_then(|c| c.as_array())
                            .cloned()
                            .unwrap_or_default();
                        let mut ids = Vec::new();
                        let mut missing_entry = Vec::new();
                        for c in &cmds {
                            if let Some(id) = c
                                .get("id")
                                .and_then(|x| x.as_str())
                                .filter(|s| !s.is_empty())
                            {
                                ids.push(id.to_string());
                                if process_like {
                                    let entry_ok = c
                                        .get("entry")
                                        .and_then(|e| e.as_array())
                                        .map(|a| {
                                            !a.is_empty()
                                                && a.iter().all(|x| {
                                                    x.as_str()
                                                        .map(|s| !s.is_empty())
                                                        .unwrap_or(false)
                                                })
                                        })
                                        .unwrap_or(false);
                                    if !entry_ok {
                                        missing_entry.push(id.to_string());
                                    }
                                }
                            } else if let Some(id) = c.as_str().filter(|s| !s.is_empty()) {
                                ids.push(id.to_string());
                                if process_like {
                                    missing_entry.push(id.to_string());
                                }
                            }
                        }
                        if ids.is_empty() {
                            errors.push(
                                "agent-commands.json has no commands with non-empty id".into(),
                            );
                        }
                        if !missing_entry.is_empty() {
                            errors.push(format!(
                                "process/edge driver requires non-empty entry argv for: {}",
                                missing_entry.join(", ")
                            ));
                        }
                        let need_device = EDGE.contains(&driver_kind.as_str())
                            || manifest.as_ref().map(|m| m.is_iot_edge()).unwrap_or(false)
                            || v.get("device_face").is_some();
                        if need_device {
                            if v.get("device_face").is_none() {
                                errors.push(
                                    "iot/edge package requires device_face in agent-commands.json"
                                        .into(),
                                );
                            } else {
                                let access = v
                                    .pointer("/device_face/access")
                                    .cloned()
                                    .unwrap_or(serde_json::json!({}));
                                let read =
                                    access.get("read").and_then(|x| x.as_bool()).unwrap_or(false);
                                let write =
                                    access.get("write").and_then(|x| x.as_bool()).unwrap_or(false);
                                let acl =
                                    access.get("acl").and_then(|x| x.as_bool()).unwrap_or(false);
                                if !read && !write && !acl {
                                    errors.push(
                                        "device_face.access must enable read and/or write and/or acl"
                                            .into(),
                                    );
                                }
                                let joined = ids.join(" ").to_ascii_lowercase();
                                if write
                                    && !(joined.contains("write")
                                        || joined.contains("actuate")
                                        || joined.contains("set"))
                                {
                                    errors.push(
                                        "device_face.access.write=true but no write-like command id"
                                            .into(),
                                    );
                                }
                                if acl && !joined.contains("acl") {
                                    errors.push(
                                        "device_face.access.acl=true but no acl-like command id"
                                            .into(),
                                    );
                                }
                            }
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

/// Write DIGESTS for lifecycle files + payload/ (excludes agpk.json; AHCP sig binds DIGESTS).
pub fn write_digests(dir: &Path) -> Result<(), AgpkError> {
    let mut lines = Vec::new();
    // agpk.json is NOT digested: it carries ahcp.signature after DIGESTS is sealed.
    // Integrity of payload/lifecycle files is via DIGESTS; AHCP sig binds id+version+DIGESTS hash.
    for name in [
        "INSTALL",
        "UNINSTALL",
        "surface.json",
        "agent-commands.json",
        "AGENT_CAPABILITIES.md",
        "USAGE.md",
    ] {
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
            "signed": false,
            "surface": if signed { serde_json::Value::String("surface.json".into()) } else { serde_json::Value::Null },
            "badge": if signed { "partial" } else { "none" },
            "signature": serde_json::Value::Null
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
    // locale default for new scaffolds
    let mut manifest_val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.join("agpk.json")).map_err(|e| {
            AgpkError::new(AgpkErrorCode::Io, e.to_string())
        })?)
        .map_err(|e| AgpkError::new(AgpkErrorCode::InvalidPackage, e.to_string()))?;
    if manifest_val.get("locale").is_none() {
        manifest_val["locale"] = serde_json::json!({ "mode": "follow_system" });
    }
    if manifest_val.get("package_kind").is_none() {
        manifest_val["package_kind"] = serde_json::json!("core");
    }
    if manifest_val.get("capability_domain").is_none() {
        manifest_val["capability_domain"] = serde_json::json!("software");
    }
    fs::write(
        dir.join("agpk.json"),
        serde_json::to_string_pretty(&manifest_val).unwrap(),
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
    if signed {
        // Seal DIGESTS then attach dev-sample AHCP signature (not for market packages).
        write_digests(dir)?;
        let dig = super::ahcp_sign::digests_file_sha256(dir)?;
        let sig = super::ahcp_sign::sign_with_dev_sample(id, version, &dig);
        let raw = fs::read_to_string(dir.join("agpk.json")).map_err(|e| {
            AgpkError::new(AgpkErrorCode::Io, e.to_string())
        })?;
        let mut v: serde_json::Value = serde_json::from_str(&raw).map_err(|e| {
            AgpkError::new(AgpkErrorCode::InvalidPackage, e.to_string())
        })?;
        v["ahcp"]["signed"] = serde_json::json!(true);
        v["ahcp"]["signature"] = serde_json::json!(sig);
        fs::write(
            dir.join("agpk.json"),
            serde_json::to_string_pretty(&v).unwrap(),
        )
        .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
        // re-validate digests (still exclude agpk.json)
        write_digests(dir)?;
        // signature binds digests; re-sign after final digests
        let dig = super::ahcp_sign::digests_file_sha256(dir)?;
        let sig = super::ahcp_sign::sign_with_dev_sample(id, version, &dig);
        v["ahcp"]["signature"] = serde_json::json!(sig);
        fs::write(
            dir.join("agpk.json"),
            serde_json::to_string_pretty(&v).unwrap(),
        )
        .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
    }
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
