//! UI primitive registry — FR-UIP-001/006/007 (IDs for Cocoa deep-bind host)

/// P0 primitive IDs (DEVPLAN WP-U0). Cocoa host maps these; kernel only knows IDs.
pub const PRIMITIVE_REGISTRY: &[&str] = &[
    "surface.open",
    "surface.set_root",
    "surface.dismiss",
    "text.block",
    "input.field",
    "button.action",
    "progress.set",
    "confirm.ask",
    // P1
    "list.bind",
    "table.bind",
    "markdown.render",
    "form.submit",
];

pub fn primitive_ids() -> &'static [&'static str] {
    PRIMITIVE_REGISTRY
}

pub fn require_primitive(id: &str) -> Result<(), String> {
    if PRIMITIVE_REGISTRY.contains(&id) {
        Ok(())
    } else {
        Err(format!("unknown ui primitive_id: {id}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fr_uip_001_registry_has_p0_surface() {
        assert!(require_primitive("surface.open").is_ok());
        assert!(require_primitive("confirm.ask").is_ok());
        assert!(require_primitive("not.a.real.primitive").is_err());
    }

    #[test]
    fn fr_uip_007_min_set_present() {
        for id in [
            "surface.open",
            "surface.set_root",
            "surface.dismiss",
            "text.block",
            "button.action",
            "input.field",
            "progress.set",
            "confirm.ask",
        ] {
            require_primitive(id).unwrap();
        }
    }
}
