//! AHCP host load / register — surfaces discovered after AGPK install (Spec §9).

use super::store::AgpkStore;
use super::types::{AgpkError, AgpkErrorCode};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SurfaceRegistration {
    pub package_id: String,
    pub surface_path: PathBuf,
    pub badge: Option<String>,
    pub registered_at: String,
    pub active: bool,
}

#[derive(Debug, Clone)]
pub struct AhcpHostRegistry {
    store: AgpkStore,
}

impl AhcpHostRegistry {
    pub fn new(store: AgpkStore) -> Self {
        Self { store }
    }

    pub fn from_env() -> Self {
        Self::new(AgpkStore::from_env())
    }

    fn index_path(&self) -> PathBuf {
        self.store.surfaces_dir().join("registry.json")
    }

    pub fn list(&self) -> Result<Vec<SurfaceRegistration>, AgpkError> {
        self.store.ensure_layout()?;
        let path = self.index_path();
        if !path.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
        serde_json::from_str(&raw)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, format!("parse surface registry: {e}")))
    }

    /// Load surface JSON, copy into host surfaces dir, register.
    pub fn register(
        &self,
        package_id: &str,
        surface_src: &Path,
        badge: Option<String>,
    ) -> Result<SurfaceRegistration, AgpkError> {
        self.store.ensure_layout()?;
        if !surface_src.is_file() {
            return Err(AgpkError::new(
                AgpkErrorCode::NotFound,
                format!("surface not found: {}", surface_src.display()),
            ));
        }
        // Minimal schema gate: must parse as JSON object with ahcp_version.
        let raw = fs::read_to_string(surface_src)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
        let v: serde_json::Value = serde_json::from_str(&raw).map_err(|e| {
            AgpkError::new(AgpkErrorCode::InvalidPackage, format!("surface json: {e}"))
        })?;
        if v.get("ahcp_version").and_then(|x| x.as_str()).is_none() {
            return Err(AgpkError::new(
                AgpkErrorCode::InvalidPackage,
                "surface missing ahcp_version",
            ));
        }
        let dest = self
            .store
            .surfaces_dir()
            .join(format!("{package_id}.surface.json"));
        fs::write(&dest, raw)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, format!("write surface: {e}")))?;

        let reg = SurfaceRegistration {
            package_id: package_id.to_string(),
            surface_path: dest,
            badge,
            registered_at: chrono::Utc::now().to_rfc3339(),
            active: true,
        };
        let mut all = self.list()?;
        all.retain(|r| r.package_id != package_id);
        all.push(reg.clone());
        self.write_all(&all)?;
        Ok(reg)
    }

    pub fn unregister(&self, package_id: &str) -> Result<(), AgpkError> {
        let mut all = self.list()?;
        if let Some(r) = all.iter().find(|r| r.package_id == package_id) {
            let _ = fs::remove_file(&r.surface_path);
        }
        all.retain(|r| r.package_id != package_id);
        self.write_all(&all)
    }

    fn write_all(&self, regs: &[SurfaceRegistration]) -> Result<(), AgpkError> {
        self.store.ensure_layout()?;
        let body = serde_json::to_string_pretty(regs)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
        fs::write(self.index_path(), body)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))
    }
}

/// Rust-side minimal SDK helpers for vendors (also re-exported for CLI).
pub mod sdk {
    use super::*;
    use crate::agpk::types::AgpkManifest;

    pub fn surface_skeleton(software_name: &str, vendor: &str) -> serde_json::Value {
        serde_json::json!({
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
            "vendor": {
                "name": vendor,
                "contact": ""
            },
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

    pub fn write_surface_scaffold(dir: &Path, software_name: &str, vendor: &str) -> Result<PathBuf, AgpkError> {
        fs::create_dir_all(dir)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
        let path = dir.join("surface.json");
        let body = serde_json::to_string_pretty(&surface_skeleton(software_name, vendor))
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
        fs::write(&path, body)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
        Ok(path)
    }

    pub fn manifest_template(id: &str, name: &str, version: &str) -> AgpkManifest {
        AgpkManifest {
            agpk_version: crate::agpk::types::AGPK_FORMAT_VERSION.into(),
            id: id.into(),
            name: name.into(),
            version: version.into(),
            os: vec![
                "agentos-x-desktop".into(),
                "agentos-x-server".into(),
            ],
            arch: vec!["x86_64".into(), "aarch64".into()],
            vendor: Some(crate::agpk::types::AgpkVendor {
                name: "Your Vendor".into(),
                url: None,
            }),
            source_class: "agent_package".into(),
            ahcp: crate::agpk::types::AgpkAhcpMeta {
                signed: false,
                surface: None,
                badge: Some("none".into()),
                signature: None,
            },
            lifecycle: crate::agpk::types::LifecycleSpec {
                install: Some(crate::agpk::types::LifecycleEntry {
                    method: "cli".into(),
                    entry: vec![
                        "sh".into(),
                        "-c".into(),
                        "cp -R payload/* \"$AGPK_INSTALL_ROOT/\"".into(),
                    ],
                }),
                uninstall: Some(crate::agpk::types::LifecycleEntry {
                    method: "cli".into(),
                    entry: vec![
                        "sh".into(),
                        "-c".into(),
                        "rm -rf \"$AGPK_INSTALL_ROOT\"".into(),
                    ],
                }),
                upgrade: None,
                verify: None,
            },
            cli: crate::agpk::types::CliSpec {
                apt_style: true,
                provides: vec![id.into()],
            },
            depends: vec![],
            conflicts: vec![],
            description: Some("AGPK package".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn register_and_list_surface() {
        let dir = tempdir().unwrap();
        let store = AgpkStore::new(dir.path().join("agpk"));
        let host = AhcpHostRegistry::new(store);
        let surface = dir.path().join("surface.json");
        fs::write(
            &surface,
            r#"{"ahcp_version":"1.0.0","badge":"experimental"}"#,
        )
        .unwrap();
        host.register("demo.hello", &surface, Some("experimental".into()))
            .unwrap();
        assert_eq!(host.list().unwrap().len(), 1);
        host.unregister("demo.hello").unwrap();
        assert!(host.list().unwrap().is_empty());
    }
}
