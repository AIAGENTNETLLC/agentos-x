//! Persistent AGPK install registry under `$AGENTX_HOME/agpk`.

use super::types::{AgpkError, AgpkErrorCode, InstalledPackage};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct AgpkStore {
    root: PathBuf,
}

impl AgpkStore {
    pub fn from_env() -> Self {
        let home = std::env::var("AGENTX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/opt/agentx"));
        Self::new(home.join("agpk"))
    }

    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn packages_dir(&self) -> PathBuf {
        self.root.join("packages")
    }

    pub fn registry_path(&self) -> PathBuf {
        self.root.join("installed.json")
    }

    pub fn receipts_dir(&self) -> PathBuf {
        self.root.join("receipts")
    }

    pub fn surfaces_dir(&self) -> PathBuf {
        self.root.join("surfaces")
    }

    /// Agent command-face registry directory (A0 C2).
    pub fn commands_dir(&self) -> PathBuf {
        self.root.join("commands")
    }

    pub fn ensure_layout(&self) -> Result<(), AgpkError> {
        for d in [
            self.root.clone(),
            self.packages_dir(),
            self.receipts_dir(),
            self.surfaces_dir(),
            self.commands_dir(),
        ] {
            fs::create_dir_all(&d).map_err(|e| {
                AgpkError::new(AgpkErrorCode::Io, format!("mkdir {}: {e}", d.display()))
            })?;
        }
        // Seed empty registry without calling write_all (avoids ensure_layout ↔ write_all recursion).
        if !self.registry_path().exists() {
            fs::write(self.registry_path(), "[]\n").map_err(|e| {
                AgpkError::new(AgpkErrorCode::Io, format!("seed registry: {e}"))
            })?;
        }
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<InstalledPackage>, AgpkError> {
        self.ensure_layout()?;
        let path = self.registry_path();
        let raw = fs::read_to_string(&path).map_err(|e| {
            AgpkError::new(
                AgpkErrorCode::Io,
                format!("read registry {}: {e}", path.display()),
            )
        })?;
        if raw.trim().is_empty() {
            return Ok(Vec::new());
        }
        serde_json::from_str(&raw).map_err(|e| {
            AgpkError::new(AgpkErrorCode::Io, format!("parse registry: {e}"))
        })
    }

    pub fn get(&self, package_id: &str) -> Result<Option<InstalledPackage>, AgpkError> {
        Ok(self
            .list()?
            .into_iter()
            .find(|p| p.package_id == package_id || p.name == package_id))
    }

    pub fn upsert(&self, pkg: InstalledPackage) -> Result<(), AgpkError> {
        let mut all = self.list()?;
        if let Some(slot) = all.iter_mut().find(|p| p.package_id == pkg.package_id) {
            *slot = pkg;
        } else {
            all.push(pkg);
        }
        self.write_all(&all)
    }

    pub fn remove(&self, package_id: &str) -> Result<Option<InstalledPackage>, AgpkError> {
        let mut all = self.list()?;
        let mut removed = None;
        all.retain(|p| {
            if p.package_id == package_id || p.name == package_id {
                removed = Some(p.clone());
                false
            } else {
                true
            }
        });
        self.write_all(&all)?;
        Ok(removed)
    }

    pub fn write_receipt(&self, receipt: &super::types::AgpkReceipt) -> Result<PathBuf, AgpkError> {
        self.ensure_layout()?;
        let path = self
            .receipts_dir()
            .join(format!("{}.json", receipt.receipt_id));
        let body = serde_json::to_string_pretty(receipt).map_err(|e| {
            AgpkError::new(AgpkErrorCode::Io, format!("serialize receipt: {e}"))
        })?;
        fs::write(&path, body).map_err(|e| {
            AgpkError::new(
                AgpkErrorCode::Io,
                format!("write receipt {}: {e}", path.display()),
            )
        })?;
        Ok(path)
    }

    fn write_all(&self, pkgs: &[InstalledPackage]) -> Result<(), AgpkError> {
        // Create dirs only — do not re-enter ensure_layout's seed path while writing.
        for d in [
            self.root.clone(),
            self.packages_dir(),
            self.receipts_dir(),
            self.surfaces_dir(),
            self.commands_dir(),
        ] {
            fs::create_dir_all(&d).map_err(|e| {
                AgpkError::new(AgpkErrorCode::Io, format!("mkdir {}: {e}", d.display()))
            })?;
        }
        let body = serde_json::to_string_pretty(pkgs)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, format!("serialize registry: {e}")))?;
        fs::write(self.registry_path(), body).map_err(|e| {
            AgpkError::new(
                AgpkErrorCode::Io,
                format!("write registry: {e}"),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn store_upsert_list_remove() {
        let dir = tempdir().unwrap();
        let store = AgpkStore::new(dir.path().join("agpk"));
        store
            .upsert(InstalledPackage {
                package_id: "demo.hello".into(),
                name: "Hello".into(),
                version: "1.0.0".into(),
                source: "agent_package".into(),
                ahcp_signed: false,
                install_path: None,
                surface_path: None,
                commands_path: None,
                installed_at: "t".into(),
                replaceable: true,
                immutable: false,
            })
            .unwrap();
        assert_eq!(store.list().unwrap().len(), 1);
        assert!(store.get("demo.hello").unwrap().is_some());
        store.remove("demo.hello").unwrap();
        assert!(store.list().unwrap().is_empty());
    }
}
