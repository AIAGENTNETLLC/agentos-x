use crate::error::{AgpkSdkError, Result};
use crate::types::{
    AgpkManifest, ALLOWED_DRIVER_KINDS, EDGE_DRIVERS, PROCESS_LIKE_DRIVERS, AGPK_FORMAT_VERSION,
};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::Path;

pub const REQUIRED_FILES: &[&str] = &["agpk.json", "DIGESTS", "INSTALL", "UNINSTALL"];

const USAGE_CANDIDATES: &[&str] = &[
    "AGENT_CAPABILITIES.md",
    "USAGE.md",
    "USAGE.txt",
    "docs/USAGE.md",
    "docs/AGENT_CAPABILITIES.md",
];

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
        if m.version.trim().is_empty() {
            errors.push("version empty".into());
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
        // package_kind / depends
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
        // locale
        if let Some(ref loc) = m.locale {
            match loc.mode.as_str() {
                "follow_system" | "package_fixed" | "agent_selectable" => {}
                other => errors.push(format!(
                    "locale.mode {other:?} not in {{follow_system, package_fixed, agent_selectable}}"
                )),
            }
            if loc.mode == "package_fixed" && loc.default.as_ref().map(|s| s.is_empty()).unwrap_or(true)
            {
                errors.push("locale.mode=package_fixed requires locale.default".into());
            }
            if loc.mode == "agent_selectable" && loc.supported.is_empty() {
                errors.push("locale.mode=agent_selectable requires locale.supported non-empty".into());
            }
        } else if m.source_class == "agent_package" {
            warnings.push(
                "locale missing — recommend locale.mode=follow_system (do not force OS LANG)"
                    .into(),
            );
        }
    }
    if dir.join("DIGESTS").is_file() {
        if let Err(e) = verify_digests(dir) {
            errors.push(format!("DIGESTS: {e}"));
        }
    }

    // A0 C1 + edge device face (agent_package only)
    let need_c1 = manifest
        .as_ref()
        .map(|m| m.source_class == "agent_package")
        .unwrap_or(true);
    if need_c1 {
        validate_command_face(dir, manifest.as_ref(), &mut errors, &mut warnings);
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

fn validate_command_face(
    dir: &Path,
    manifest: Option<&AgpkManifest>,
    errors: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    let ac = dir.join("agent-commands.json");
    if !ac.is_file() {
        errors.push(
            "missing required file: agent-commands.json (C1 agent command face)".into(),
        );
        // still check usage
    } else {
        match fs::read_to_string(&ac) {
            Ok(raw) => match serde_json::from_str::<serde_json::Value>(&raw) {
                Ok(v) => {
                    let cmds = v
                        .get("commands")
                        .and_then(|c| c.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let mut ids = Vec::new();
                    let mut missing_entry = Vec::new();
                    let driver_kind = v
                        .get("driver")
                        .and_then(|d| d.get("kind"))
                        .and_then(|k| k.as_str())
                        .unwrap_or("process")
                        .to_ascii_lowercase();
                    if !ALLOWED_DRIVER_KINDS.contains(&driver_kind.as_str()) {
                        errors.push(format!(
                            "driver.kind={driver_kind:?} not in allowed set {ALLOWED_DRIVER_KINDS:?}"
                        ));
                    }
                    let process_like = PROCESS_LIKE_DRIVERS.contains(&driver_kind.as_str());
                    for c in &cmds {
                        if let Some(id) = c.get("id").and_then(|x| x.as_str()).filter(|s| !s.is_empty())
                        {
                            ids.push(id.to_string());
                            if process_like {
                                let entry_ok = c
                                    .get("entry")
                                    .and_then(|e| e.as_array())
                                    .map(|a| {
                                        !a.is_empty()
                                            && a.iter().all(|x| {
                                                x.as_str().map(|s| !s.is_empty()).unwrap_or(false)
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

                    let need_device = EDGE_DRIVERS.contains(&driver_kind.as_str())
                        || manifest.map(|m| m.is_iot_edge()).unwrap_or(false)
                        || v.get("device_face").is_some();
                    if need_device {
                        validate_device_face(&v, &ids, errors, warnings);
                    }
                }
                Err(e) => errors.push(format!("agent-commands.json invalid JSON: {e}")),
            },
            Err(e) => errors.push(format!("agent-commands.json unreadable: {e}")),
        }
    }

    let has_usage = USAGE_CANDIDATES.iter().any(|n| dir.join(n).is_file());
    if !has_usage {
        errors.push(
            "missing usage guidance (AGENT_CAPABILITIES.md or USAGE.md required — C1)".into(),
        );
    }
}

fn validate_device_face(
    doc: &serde_json::Value,
    command_ids: &[String],
    errors: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    let face = match doc.get("device_face") {
        Some(f) => f,
        None => {
            errors.push(
                "iot/edge package requires device_face (schema agpk.device-face.v1) in agent-commands.json"
                    .into(),
            );
            return;
        }
    };
    let access = face.get("access").cloned().unwrap_or(serde_json::json!({}));
    let read = access.get("read").and_then(|x| x.as_bool()).unwrap_or(false);
    let write = access.get("write").and_then(|x| x.as_bool()).unwrap_or(false);
    let acl = access.get("acl").and_then(|x| x.as_bool()).unwrap_or(false);
    let subscribe = access
        .get("subscribe")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);

    if !read && !write && !acl {
        errors.push(
            "device_face.access must enable at least one of read/write/acl (IoT agent capability)"
                .into(),
        );
    }

    let ids_lower: Vec<String> = command_ids.iter().map(|s| s.to_ascii_lowercase()).collect();
    let has = |needles: &[&str]| {
        ids_lower.iter().any(|id| needles.iter().any(|n| id.contains(n)))
    };

    if read && !has(&[".device.read", "device.read", ".telemetry", ".read"]) {
        // also allow group-only packages that use short ids — soft for now if any read-like
        if !has(&["read", "get", "telemetry", "list"]) {
            errors.push(
                "device_face.access.read=true but no read/list/telemetry-like command id".into(),
            );
        } else {
            warnings.push(
                "device_face read=true: prefer stable ids like {pkg}.device.read".into(),
            );
        }
    }
    if write && !has(&[".device.write", "device.write", ".actuate", "write", "set"]) {
        errors.push(
            "device_face.access.write=true but no write/actuate-like command id".into(),
        );
    }
    if acl && !has(&[".device.acl", "device.acl", ".acl.", "acl"]) {
        errors.push("device_face.access.acl=true but no acl-like command id".into());
    }
    if subscribe && !has(&["subscribe", "stream", "watch"]) {
        warnings.push(
            "device_face.access.subscribe=true but no subscribe/stream command id".into(),
        );
    }

    let transports = face
        .get("transports")
        .and_then(|t| t.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    if transports == 0 {
        warnings.push("device_face.transports empty — declare mqtt/coap/modbus/…".into());
    }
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
    for name in [
        "agpk.json",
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

/// Ensure INSTALL/UNINSTALL/payload, write DIGESTS, validate (incl. C1).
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
