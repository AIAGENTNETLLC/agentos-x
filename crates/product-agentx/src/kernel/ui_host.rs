//! UI host invoke path (Rust side of Cocoa deep-bind) — FR-UIP-003/004
//! Real Cocoa lives in darwin/agentos-ui-runtime; this module is the kernel-facing
//! host adapter that validates primitives and records invoke results for tests/CI.

use super::abi::{OpStatus, UiPrimitiveCall, UiPrimitiveResult};
use super::primitives::require_primitive;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostInvokeRecord {
    pub primitive_id: String,
    pub scene_id: String,
    pub rev: u64,
    pub ok: bool,
}

/// In-process UI host used when Swift runtime is not linked (Linux CI / unit tests).
/// macOS product path: Swift host implements the same IDs against AppKit/SwiftUI.
#[derive(Debug, Default)]
pub struct InProcessUiHost {
    open_scenes: Mutex<Vec<String>>,
    log: Mutex<Vec<HostInvokeRecord>>,
}

impl InProcessUiHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// FR-UIP-003/004: invoke a registered primitive; unknown ID → Error.
    pub fn invoke(&self, call: &UiPrimitiveCall) -> UiPrimitiveResult {
        if let Err(e) = require_primitive(&call.primitive_id) {
            return UiPrimitiveResult {
                status: OpStatus::Error,
                summary: e,
                artifacts: serde_json::json!({ "code": "unknown_primitive" }),
                next_actions: vec!["Use an ID from PRIMITIVE_REGISTRY".into()],
            };
        }

        let mut scenes = self.open_scenes.lock().expect("scenes");
        let mut log = self.log.lock().expect("log");

        let (ok, summary) = match call.primitive_id.as_str() {
            "surface.open" => {
                if !scenes.contains(&call.scene_id) {
                    scenes.push(call.scene_id.clone());
                }
                (true, format!("opened scene {}", call.scene_id))
            }
            "surface.dismiss" => {
                scenes.retain(|s| s != &call.scene_id);
                (true, format!("dismissed scene {}", call.scene_id))
            }
            "surface.set_root" | "text.block" | "button.action" | "input.field"
            | "progress.set" | "confirm.ask" | "list.bind" | "table.bind"
            | "markdown.render" | "form.submit" => {
                if !scenes.contains(&call.scene_id) {
                    return UiPrimitiveResult {
                        status: OpStatus::Error,
                        summary: format!("scene {} not open", call.scene_id),
                        artifacts: serde_json::json!({ "code": "scene_not_open" }),
                        next_actions: vec!["Call surface.open first".into()],
                    };
                }
                (true, format!("applied {}", call.primitive_id))
            }
            other => (false, format!("unhandled {other}")),
        };

        log.push(HostInvokeRecord {
            primitive_id: call.primitive_id.clone(),
            scene_id: call.scene_id.clone(),
            rev: call.rev,
            ok,
        });

        UiPrimitiveResult {
            status: if ok { OpStatus::Ok } else { OpStatus::Error },
            summary,
            artifacts: serde_json::json!({
                "open_scenes": scenes.clone(),
                "rev": call.rev,
            }),
            next_actions: vec![],
        }
    }

    pub fn open_scene_count(&self) -> usize {
        self.open_scenes.lock().expect("scenes").len()
    }

    pub fn invoke_log(&self) -> Vec<HostInvokeRecord> {
        self.log.lock().expect("log").clone()
    }

    /// FR-CMP-003 path: run a full compose plan through the host.
    pub fn run_plan(&self, steps: &[UiPrimitiveCall]) -> Result<usize, String> {
        let mut n = 0;
        for step in steps {
            let r = self.invoke(step);
            if !matches!(r.status, OpStatus::Ok) {
                return Err(r.summary);
            }
            n += 1;
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::compose::compose_progress_slice;

    #[test]
    fn fr_uip_003_open_and_dismiss_scene() {
        let host = InProcessUiHost::new();
        let open = UiPrimitiveCall {
            primitive_id: "surface.open".into(),
            args: serde_json::json!({"title": "t"}),
            scene_id: "s1".into(),
            rev: 1,
        };
        let r = host.invoke(&open);
        assert!(matches!(r.status, OpStatus::Ok));
        assert_eq!(host.open_scene_count(), 1);
        let dismiss = UiPrimitiveCall {
            primitive_id: "surface.dismiss".into(),
            args: serde_json::json!({}),
            scene_id: "s1".into(),
            rev: 2,
        };
        assert!(matches!(host.invoke(&dismiss).status, OpStatus::Ok));
        assert_eq!(host.open_scene_count(), 0);
    }

    #[test]
    fn fr_uip_001_unknown_primitive_errors() {
        let host = InProcessUiHost::new();
        let r = host.invoke(&UiPrimitiveCall {
            primitive_id: "not.real".into(),
            args: serde_json::json!({}),
            scene_id: "s".into(),
            rev: 1,
        });
        assert!(matches!(r.status, OpStatus::Error));
    }

    #[test]
    fn fr_cmp_003_compose_plan_runs_on_host() {
        let host = InProcessUiHost::new();
        let plan = compose_progress_slice("g-host").unwrap();
        let n = host.run_plan(&plan.steps).expect("plan");
        assert!(n >= 3);
        assert_eq!(host.open_scene_count(), 0); // dismissed at end
        let log = host.invoke_log();
        assert!(log.iter().any(|r| r.primitive_id == "progress.set"));
    }
}
