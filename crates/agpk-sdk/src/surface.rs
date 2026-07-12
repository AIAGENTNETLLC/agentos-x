use crate::error::{AgpkSdkError, Result};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};

pub fn surface_skeleton(software_name: &str, vendor: &str) -> serde_json::Value {
    json!({
        "ahcp_version": "1.0.0",
        "badge": "experimental",
        "software": {
            "name": software_name,
            "title": software_name,
            "version": "0.1.0",
            "product_class": "application",
            "description": "AHCP surface scaffold — fill features/commands/parity_tasks",
            "platforms": ["agentos-x-desktop", "agentos-x-server"]
        },
        "vendor": { "name": vendor, "contact": "" },
        "features": [],
        "uncovered_features": ["declare-features"],
        "commands": [],
        "parity_tasks": [],
        "conformance": {
            "schema_validated": false,
            "dispatch_aligned": false
        }
    })
}

pub fn write_surface_scaffold(dir: &Path, software_name: &str, vendor: &str) -> Result<PathBuf> {
    fs::create_dir_all(dir).map_err(|e| AgpkSdkError::Io(e.to_string()))?;
    let path = dir.join("surface.json");
    let body = serde_json::to_string_pretty(&surface_skeleton(software_name, vendor))
        .map_err(|e| AgpkSdkError::Io(e.to_string()))?;
    fs::write(&path, body).map_err(|e| AgpkSdkError::Io(e.to_string()))?;
    Ok(path)
}
