//! Image preinstall channel — runtime deps (browser), not business apps (Spec §8).

use super::types::InstalledPackage;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PreinstallEntry {
    pub package_id: String,
    pub name: String,
    pub version: String,
    pub path: Option<PathBuf>,
    pub kind: String,
    pub replaceable: bool,
    pub immutable: bool,
}

/// Discover preinstalled runtime capabilities on this host.
pub fn discover_preinstalls() -> Vec<PreinstallEntry> {
    let mut out = Vec::new();
    if let Some(browser) = discover_browser_runtime() {
        out.push(browser);
    }
    // Platform core marker (immutable product surface, not a third-party app).
    out.push(PreinstallEntry {
        package_id: "org.agentnet.agentos-x.core".into(),
        name: "AgentOS X Core".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        path: Some(PathBuf::from("/opt/agentx")),
        kind: "platform_core".into(),
        replaceable: false,
        immutable: true,
    });
    out
}

pub fn discover_browser_runtime() -> Option<PreinstallEntry> {
    let candidates = browser_roots();
    for root in candidates {
        if let Some(bin) = find_headless_shell(&root) {
            return Some(PreinstallEntry {
                package_id: "org.chromium.Chromium.runtime".into(),
                name: "Chromium browser runtime".into(),
                version: detect_version_label(&bin),
                path: Some(bin),
                kind: "runtime_browser".into(),
                replaceable: true,
                immutable: false,
            });
        }
    }
    // PATH fallback
    for name in ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable"] {
        if which(name) {
            return Some(PreinstallEntry {
                package_id: "org.chromium.Chromium.runtime".into(),
                name: "Chromium browser runtime (PATH)".into(),
                version: "path".into(),
                path: Some(PathBuf::from(name)),
                kind: "runtime_browser".into(),
                replaceable: true,
                immutable: false,
            });
        }
    }
    None
}

fn browser_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(p) = std::env::var("PLAYWRIGHT_BROWSERS_PATH") {
        roots.push(PathBuf::from(p));
    }
    if let Ok(p) = std::env::var("AGENTX_BROWSER_BINARY") {
        if let Some(parent) = Path::new(&p).parent() {
            roots.push(parent.to_path_buf());
        }
    }
    roots.push(PathBuf::from("/opt/agentx/browsers"));
    roots
}

fn find_headless_shell(root: &Path) -> Option<PathBuf> {
    if !root.exists() {
        return None;
    }
    // Walk shallow: */chrome*/headless_shell or */*/chrome-headless-shell
    walk_find(root, 0, 5, &|p| {
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        name == "headless_shell" || name == "chrome-headless-shell" || name == "chrome"
    })
}

fn walk_find(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    pred: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if depth > max_depth {
        return None;
    }
    let rd = std::fs::read_dir(dir).ok()?;
    for ent in rd.flatten() {
        let ft = ent.file_type().ok()?;
        // Skip symlink dirs to avoid cycles (e.g. nested browser cache links).
        if ft.is_symlink() {
            continue;
        }
        let p = ent.path();
        if ft.is_file() && pred(&p) {
            return Some(p);
        }
        if ft.is_dir() {
            if let Some(found) = walk_find(&p, depth + 1, max_depth, pred) {
                return Some(found);
            }
        }
    }
    None
}

fn detect_version_label(bin: &Path) -> String {
    bin.parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_string()
}

fn which(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                let p = dir.join(name);
                p.is_file()
            })
        })
        .unwrap_or(false)
}

impl From<PreinstallEntry> for InstalledPackage {
    fn from(e: PreinstallEntry) -> Self {
        InstalledPackage {
            package_id: e.package_id,
            name: e.name,
            version: e.version,
            source: "preinstall".into(),
            ahcp_signed: true, // first-party image content treated as platform-signed
            install_path: e.path,
            surface_path: None,
            commands_path: None,
            installed_at: "image".into(),
            replaceable: e.replaceable,
            immutable: e.immutable,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discover_returns_core_at_least() {
        let list = discover_preinstalls();
        assert!(list.iter().any(|e| e.package_id.contains("agentos-x.core")));
    }
}
