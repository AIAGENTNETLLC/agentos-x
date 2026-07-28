//! AHCP host load / register — surfaces + **agent command faces** after AGPK install.
//!
//! A0: install writes system registry so agents can list_commands without re-baking ISO.

use super::store::AgpkStore;
use super::types::{
    AgpkCommandEntry, AgpkError, AgpkErrorCode, CommandFaceRegistration,
};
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

    // ── Command face registry (A0 C2–C3) ─────────────────────────────────

    fn commands_index_path(&self) -> PathBuf {
        self.store.commands_dir().join("registry.json")
    }

    pub fn list_command_faces(&self) -> Result<Vec<CommandFaceRegistration>, AgpkError> {
        self.store.ensure_layout()?;
        let path = self.commands_index_path();
        if !path.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
        serde_json::from_str(&raw).map_err(|e| {
            AgpkError::new(AgpkErrorCode::Io, format!("parse commands registry: {e}"))
        })
    }

    /// Register agent-commands.json from package into system registry.
    /// Requires non-empty command ids (C1).
    pub fn register_commands(
        &self,
        package_id: &str,
        version: &str,
        commands_src: &Path,
        usage_src: Option<&Path>,
    ) -> Result<CommandFaceRegistration, AgpkError> {
        self.register_commands_with_docs(package_id, version, commands_src, usage_src, None)
    }

    /// Register command face + optional `agpk.json` docs pointers (longform on market repo).
    pub fn register_commands_with_docs(
        &self,
        package_id: &str,
        version: &str,
        commands_src: &Path,
        usage_src: Option<&Path>,
        docs: Option<serde_json::Value>,
    ) -> Result<CommandFaceRegistration, AgpkError> {
        self.store.ensure_layout()?;
        if !commands_src.is_file() {
            return Err(AgpkError::new(
                AgpkErrorCode::InvalidPackage,
                format!(
                    "agent-commands.json required for install registration: {}",
                    commands_src.display()
                ),
            ));
        }
        let raw = fs::read_to_string(commands_src)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
        let v: serde_json::Value = serde_json::from_str(&raw).map_err(|e| {
            AgpkError::new(
                AgpkErrorCode::InvalidPackage,
                format!("agent-commands.json: {e}"),
            )
        })?;
        let cmds = v
            .get("commands")
            .and_then(|c| c.as_array())
            .cloned()
            .unwrap_or_default();
        let mut command_ids = Vec::new();
        for c in &cmds {
            if let Some(id) = c.get("id").and_then(|x| x.as_str()) {
                if !id.is_empty() {
                    command_ids.push(id.to_string());
                }
            } else if let Some(id) = c.as_str() {
                if !id.is_empty() {
                    command_ids.push(id.to_string());
                }
            }
        }
        if command_ids.is_empty() {
            return Err(AgpkError::new(
                AgpkErrorCode::InvalidPackage,
                "agent-commands.json has no commands with id — package rejected at install",
            ));
        }
        let dest = self
            .store
            .commands_dir()
            .join(format!("{package_id}.commands.json"));
        fs::write(&dest, raw).map_err(|e| {
            AgpkError::new(AgpkErrorCode::Io, format!("write commands registry file: {e}"))
        })?;

        let mut usage_path = None;
        if let Some(u) = usage_src {
            if u.is_file() {
                let udest = self
                    .store
                    .commands_dir()
                    .join(format!("{package_id}.USAGE.md"));
                let body = fs::read(u).map_err(|e| {
                    AgpkError::new(AgpkErrorCode::Io, format!("read usage guidance: {e}"))
                })?;
                fs::write(&udest, body).map_err(|e| {
                    AgpkError::new(AgpkErrorCode::Io, format!("write usage guidance: {e}"))
                })?;
                usage_path = Some(udest);
            }
        }

        let reg = CommandFaceRegistration {
            package_id: package_id.to_string(),
            version: version.to_string(),
            commands_path: dest,
            usage_path,
            docs,
            command_count: command_ids.len(),
            command_ids,
            registered_at: chrono::Utc::now().to_rfc3339(),
            active: true,
        };
        let mut all = self.list_command_faces()?;
        all.retain(|r| r.package_id != package_id);
        all.push(reg.clone());
        self.write_command_faces(&all)?;
        Ok(reg)
    }

    pub fn unregister_commands(&self, package_id: &str) -> Result<(), AgpkError> {
        let mut all = self.list_command_faces()?;
        if let Some(r) = all.iter().find(|r| r.package_id == package_id) {
            let _ = fs::remove_file(&r.commands_path);
            if let Some(u) = &r.usage_path {
                let _ = fs::remove_file(u);
            }
        }
        all.retain(|r| r.package_id != package_id);
        self.write_command_faces(&all)
    }

    fn write_command_faces(&self, regs: &[CommandFaceRegistration]) -> Result<(), AgpkError> {
        self.store.ensure_layout()?;
        let body = serde_json::to_string_pretty(regs)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
        fs::write(self.commands_index_path(), body)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))
    }

    /// First-class agent discovery: all registered command ids (optionally filter by package).
    pub fn list_commands(
        &self,
        package_id: Option<&str>,
    ) -> Result<Vec<AgpkCommandEntry>, AgpkError> {
        let mut out = Vec::new();
        for face in self.list_command_faces()? {
            if !face.active {
                continue;
            }
            if let Some(pid) = package_id {
                if face.package_id != pid {
                    continue;
                }
            }
            let raw = fs::read_to_string(&face.commands_path).map_err(|e| {
                AgpkError::new(
                    AgpkErrorCode::Io,
                    format!("read {}: {e}", face.commands_path.display()),
                )
            })?;
            let v: serde_json::Value = serde_json::from_str(&raw).map_err(|e| {
                AgpkError::new(AgpkErrorCode::Io, format!("parse commands: {e}"))
            })?;
            let cmds = v
                .get("commands")
                .and_then(|c| c.as_array())
                .cloned()
                .unwrap_or_default();
            for c in cmds {
                let id = c
                    .get("id")
                    .and_then(|x| x.as_str())
                    .or_else(|| c.as_str())
                    .unwrap_or("")
                    .to_string();
                if id.is_empty() {
                    continue;
                }
                let entry = c.get("entry").and_then(|e| {
                    e.as_array().map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(|s| s.to_string()))
                            .collect::<Vec<_>>()
                    })
                });
                let entry = entry.filter(|v| !v.is_empty());
                out.push(AgpkCommandEntry {
                    id,
                    title: c
                        .get("title")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string()),
                    alias: c
                        .get("alias")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string()),
                    group: c
                        .get("group")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string()),
                    risk: c
                        .get("risk")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string()),
                    entry,
                    package_id: face.package_id.clone(),
                });
            }
        }
        Ok(out)
    }

    /// Load full agent-commands.json value for a registered package.
    pub fn load_commands_doc(
        &self,
        package_id: &str,
    ) -> Result<serde_json::Value, AgpkError> {
        let face = self
            .list_command_faces()?
            .into_iter()
            .find(|f| f.package_id == package_id && f.active)
            .ok_or_else(|| {
                AgpkError::new(
                    AgpkErrorCode::NotFound,
                    format!("no command face registered for {package_id}"),
                )
            })?;
        let raw = fs::read_to_string(&face.commands_path).map_err(|e| {
            AgpkError::new(
                AgpkErrorCode::Io,
                format!("read {}: {e}", face.commands_path.display()),
            )
        })?;
        serde_json::from_str(&raw)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, format!("parse commands: {e}")))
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
            package_kind: Some("core".into()),
            capability_domain: Some("software".into()),
            locale: Some(serde_json::json!({ "mode": "follow_system" })),
            edge: None,
            docs: None,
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

    #[test]
    fn register_commands_and_list_commands() {
        let dir = tempdir().unwrap();
        let store = AgpkStore::new(dir.path().join("agpk"));
        let host = AhcpHostRegistry::new(store);
        let cmds = dir.path().join("agent-commands.json");
        fs::write(
            &cmds,
            r#"{"schema":"agpk.agent-commands.v1","commands":[{"id":"demo.run","title":"Run"},{"id":"demo.stop"}]}"#,
        )
        .unwrap();
        let usage = dir.path().join("USAGE.md");
        fs::write(&usage, "# use demo.run\n").unwrap();
        let reg = host
            .register_commands("demo.pkg", "1.0.0", &cmds, Some(&usage))
            .unwrap();
        assert_eq!(reg.command_count, 2);
        assert!(reg.commands_path.exists());
        let listed = host.list_commands(None).unwrap();
        assert_eq!(listed.len(), 2);
        assert!(listed.iter().any(|c| c.id == "demo.run"));
        assert!(listed.iter().all(|c| c.package_id == "demo.pkg"));
        let filtered = host.list_commands(Some("demo.pkg")).unwrap();
        assert_eq!(filtered.len(), 2);
        host.unregister_commands("demo.pkg").unwrap();
        assert!(host.list_commands(None).unwrap().is_empty());
    }

    #[test]
    fn empty_command_face_rejected_at_register() {
        let dir = tempdir().unwrap();
        let store = AgpkStore::new(dir.path().join("agpk"));
        let host = AhcpHostRegistry::new(store);
        let cmds = dir.path().join("agent-commands.json");
        fs::write(&cmds, r#"{"commands":[]}"#).unwrap();
        let err = host
            .register_commands("bad.pkg", "0.1.0", &cmds, None)
            .unwrap_err();
        assert!(err.to_string().contains("no commands"));
    }
}
