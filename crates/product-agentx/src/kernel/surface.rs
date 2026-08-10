//! System Surface B catalog — FR-SRF-001/002/003/004 (thin OS entry, not agent App)
//! Catalog is data the Swift Surface client will render; business logic stays in kernel.

use serde::{Deserialize, Serialize};

/// Fixed system-surface pages (B stage). FR-SRF-001..003.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfacePage {
    Workbench,
    Command,
    Settings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SurfaceNavItem {
    pub page: SurfacePage,
    pub title: String,
    pub kernel_methods: Vec<String>,
}

/// FR-SRF-004: surface only calls kernel RPC — no embedded tool execution.
pub fn surface_b_nav() -> Vec<SurfaceNavItem> {
    vec![
        SurfaceNavItem {
            page: SurfacePage::Workbench,
            title: "Workbench".into(),
            kernel_methods: vec![
                "kernel.health".into(),
                "kernel.goal.list".into(),
                "kernel.goal.status".into(),
                "kernel.goal.stop".into(),
            ],
        },
        SurfaceNavItem {
            page: SurfacePage::Command,
            title: "Command".into(),
            kernel_methods: vec![
                "kernel.goal.submit".into(),
                "kernel.compose.progress".into(),
                "kernel.ui.invoke".into(),
                "kernel.ui.events.poll".into(),
            ],
        },
        SurfaceNavItem {
            page: SurfacePage::Settings,
            title: "Settings".into(),
            kernel_methods: vec![
                "kernel.health".into(),
                "kernel.policy.check".into(),
                "kernel.surface.nav".into(),
            ],
        },
    ]
}

/// Settings capability catalog (migrated from Linux settings *capabilities*, not UI).
/// FR-SRF-007: not copying agentos-settings UI.
pub fn settings_capability_catalog() -> Vec<&'static str> {
    vec![
        "system.update",
        "network.status",
        "ime.control",
        "device.serial_lookup",
        "kernel.health",
        "license.ls_validate",
    ]
}

/// FR-SRF-004: Surface must not list tool execution methods as local handlers.
pub fn surface_forbidden_local_tools() -> &'static [&'static str] {
    &["shell.exec", "im.send", "office.dispatch", "app.launch"]
}

pub fn surface_page_is_allowed(page: &SurfacePage) -> bool {
    surface_b_nav().iter().any(|n| &n.page == page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fr_srf_001_003_nav_has_three_pages() {
        let nav = surface_b_nav();
        assert_eq!(nav.len(), 3);
        assert!(nav.iter().any(|n| n.page == SurfacePage::Workbench));
        assert!(nav.iter().any(|n| n.page == SurfacePage::Command));
        assert!(nav.iter().any(|n| n.page == SurfacePage::Settings));
        for item in &nav {
            assert!(!item.kernel_methods.is_empty());
            for m in &item.kernel_methods {
                assert!(m.starts_with("kernel."), "surface only talks to kernel: {m}");
            }
        }
    }

    #[test]
    fn fr_srf_004_no_local_tool_execution_in_nav() {
        let nav = surface_b_nav();
        for item in nav {
            for m in item.kernel_methods {
                for bad in surface_forbidden_local_tools() {
                    assert_ne!(m, *bad);
                }
            }
        }
    }

    #[test]
    fn fr_srf_007_settings_catalog_not_linux_ui_copy() {
        let c = settings_capability_catalog();
        assert!(c.contains(&"kernel.health"));
        assert!(!c.iter().any(|x| x.contains("gnome") || x.contains("cosmic")));
    }
}
