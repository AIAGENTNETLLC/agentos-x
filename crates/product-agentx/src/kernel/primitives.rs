//! UI primitive registry — FR-UIP-001/006/007
//! True source: `ui_primitives.json` (include_str); Swift embeds same IDs.

use serde::Deserialize;
use std::sync::OnceLock;

const UI_PRIMITIVES_JSON: &str = include_str!("ui_primitives.json");

#[derive(Debug, Deserialize)]
struct PrimitiveFile {
    version: String,
    primitives: Vec<PrimitiveEntry>,
}

#[derive(Debug, Deserialize, Clone)]
struct PrimitiveEntry {
    id: String,
    #[allow(dead_code)]
    priority: String,
    #[allow(dead_code)]
    cocoa: String,
}

static REGISTRY: OnceLock<Vec<String>> = OnceLock::new();
static REGISTRY_VERSION: OnceLock<String> = OnceLock::new();

fn load() -> &'static [String] {
    REGISTRY.get_or_init(|| {
        let f: PrimitiveFile =
            serde_json::from_str(UI_PRIMITIVES_JSON).expect("ui_primitives.json parse");
        let _ = REGISTRY_VERSION.set(f.version);
        f.primitives.into_iter().map(|p| p.id).collect()
    })
}

/// Registry version from ui_primitives.json (semver string).
pub fn registry_version() -> &'static str {
    let _ = load();
    REGISTRY_VERSION.get().map(|s| s.as_str()).unwrap_or("0.0.0")
}

/// All known primitive IDs (order from JSON).
pub fn primitive_ids() -> Vec<&'static str> {
    load().iter().map(|s| s.as_str()).collect()
}

/// P0 minimum set FR-UIP-007.
pub const P0_PRIMITIVES: &[&str] = &[
    "surface.open",
    "surface.set_root",
    "surface.dismiss",
    "text.block",
    "input.field",
    "button.action",
    "progress.set",
    "confirm.ask",
];

pub fn require_primitive(id: &str) -> Result<(), String> {
    if load().iter().any(|x| x == id) {
        Ok(())
    } else {
        Err(format!("unknown ui primitive_id: {id}"))
    }
}

/// Legacy const for call sites expecting slice — prefer primitive_ids().
pub fn primitive_registry_slice() -> &'static [String] {
    load()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fr_uip_001_registry_has_p0_surface() {
        assert!(require_primitive("surface.open").is_ok());
        assert!(require_primitive("confirm.ask").is_ok());
        assert!(require_primitive("not.a.real.primitive").is_err());
        assert!(!registry_version().is_empty());
    }

    #[test]
    fn fr_uip_007_min_set_present() {
        for id in P0_PRIMITIVES {
            require_primitive(id).unwrap();
        }
    }

    #[test]
    fn fr_uip_006_json_source_lists_all() {
        let ids = primitive_ids();
        assert!(ids.len() >= 12);
        assert!(ids.contains(&"list.bind"));
        assert!(ids.contains(&"markdown.render"));
    }
}
