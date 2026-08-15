//! UI host invoke path (Rust side of Cocoa deep-bind) — FR-UIP-003/004/005
//! Real Cocoa lives outside this repo (`darwin-agentos/agentos-ui-runtime`); this module is the kernel-facing
//! host adapter that validates primitives and records invoke results for tests/CI.

use super::abi::{OpStatus, UiEvent, UiPrimitiveCall, UiPrimitiveResult};
use super::primitives::require_primitive;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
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
    /// FR-UIP-005 queue: human actions on primitives for kernel to drain.
    events: Mutex<Vec<UiEvent>>,
    event_seq: AtomicU64,
}

impl InProcessUiHost {
    pub fn new() -> Self {
        Self::default()
    }

    fn next_event_id(&self) -> String {
        let n = self.event_seq.fetch_add(1, Ordering::Relaxed) + 1;
        format!("uievt-{n}")
    }

    /// FR-UIP-005: push a human UI event (button / confirm / input).
    pub fn push_event(&self, mut event: UiEvent) -> UiEvent {
        if event.event_id.trim().is_empty() {
            event.event_id = self.next_event_id();
        }
        self.events.lock().expect("events").push(event.clone());
        event
    }

    /// Drain up to `limit` events (0 = all). FR-UIP-005 kernel consumption path.
    pub fn poll_events(&self, limit: usize) -> Vec<UiEvent> {
        let mut q = self.events.lock().expect("events");
        if limit == 0 || limit >= q.len() {
            return std::mem::take(&mut *q);
        }
        q.drain(0..limit).collect()
    }

    pub fn pending_event_count(&self) -> usize {
        self.events.lock().expect("events").len()
    }

    /// FR-UIP-003/004: invoke a registered primitive; unknown ID → Error.
    /// Interactive primitives also enqueue a synthetic ui.event so the kernel
    /// can continue without a separate App process (headless/CI).
    pub fn invoke(&self, call: &UiPrimitiveCall) -> UiPrimitiveResult {
        if let Err(e) = require_primitive(&call.primitive_id) {
            return UiPrimitiveResult {
                status: OpStatus::Error,
                summary: e,
                artifacts: serde_json::json!({ "code": "unknown_primitive" }),
                next_actions: vec!["Use an ID from ui_primitives.json registry".into()],
            };
        }

        let mut scenes = self.open_scenes.lock().expect("scenes");
        let mut log = self.log.lock().expect("log");

        let (ok, summary, emit_event) = match call.primitive_id.as_str() {
            "surface.open" => {
                if !scenes.contains(&call.scene_id) {
                    scenes.push(call.scene_id.clone());
                }
                (true, format!("opened scene {}", call.scene_id), None)
            }
            "surface.dismiss" => {
                scenes.retain(|s| s != &call.scene_id);
                (true, format!("dismissed scene {}", call.scene_id), None)
            }
            "button.action" => {
                if !scenes.contains(&call.scene_id) {
                    return UiPrimitiveResult {
                        status: OpStatus::Error,
                        summary: format!("scene {} not open", call.scene_id),
                        artifacts: serde_json::json!({ "code": "scene_not_open" }),
                        next_actions: vec!["Call surface.open first".into()],
                    };
                }
                let action_id = call
                    .args
                    .get("action_id")
                    .or_else(|| call.args.get("id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("default");
                (
                    true,
                    format!("applied button.action action_id={action_id}"),
                    Some(UiEvent {
                        event_id: String::new(),
                        scene_id: call.scene_id.clone(),
                        kind: "button.press".into(),
                        primitive_id: call.primitive_id.clone(),
                        payload: serde_json::json!({ "action_id": action_id }),
                        rev: call.rev,
                    }),
                )
            }
            "confirm.ask" => {
                if !scenes.contains(&call.scene_id) {
                    return UiPrimitiveResult {
                        status: OpStatus::Error,
                        summary: format!("scene {} not open", call.scene_id),
                        artifacts: serde_json::json!({ "code": "scene_not_open" }),
                        next_actions: vec!["Call surface.open first".into()],
                    };
                }
                // Headless default: affirmative path unless args.answer == "no".
                let answer = call
                    .args
                    .get("answer")
                    .and_then(|v| v.as_str())
                    .unwrap_or("yes");
                let kind = if answer == "no" {
                    "confirm.no"
                } else {
                    "confirm.yes"
                };
                (
                    true,
                    format!("applied confirm.ask answer={answer}"),
                    Some(UiEvent {
                        event_id: String::new(),
                        scene_id: call.scene_id.clone(),
                        kind: kind.into(),
                        primitive_id: call.primitive_id.clone(),
                        payload: serde_json::json!({ "answer": answer }),
                        rev: call.rev,
                    }),
                )
            }
            "markdown.render" => {
                if !scenes.contains(&call.scene_id) {
                    return UiPrimitiveResult {
                        status: OpStatus::Error,
                        summary: format!("scene {} not open", call.scene_id),
                        artifacts: serde_json::json!({ "code": "scene_not_open" }),
                        next_actions: vec!["Call surface.open first".into()],
                    };
                }
                let content = call
                    .args
                    .get("content")
                    .or_else(|| call.args.get("text"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                (
                    true,
                    format!("applied markdown.render chars={}", content.len()),
                    None,
                )
            }
            "form.submit" => {
                if !scenes.contains(&call.scene_id) {
                    return UiPrimitiveResult {
                        status: OpStatus::Error,
                        summary: format!("scene {} not open", call.scene_id),
                        artifacts: serde_json::json!({ "code": "scene_not_open" }),
                        next_actions: vec!["Call surface.open first".into()],
                    };
                }
                (
                    true,
                    "applied form.submit".into(),
                    Some(UiEvent {
                        event_id: String::new(),
                        scene_id: call.scene_id.clone(),
                        kind: "form.submit".into(),
                        primitive_id: call.primitive_id.clone(),
                        payload: call.args.clone(),
                        rev: call.rev,
                    }),
                )
            }
            "surface.set_root" | "text.block" | "input.field" | "progress.set" | "list.bind"
            | "table.bind" => {
                if !scenes.contains(&call.scene_id) {
                    return UiPrimitiveResult {
                        status: OpStatus::Error,
                        summary: format!("scene {} not open", call.scene_id),
                        artifacts: serde_json::json!({ "code": "scene_not_open" }),
                        next_actions: vec!["Call surface.open first".into()],
                    };
                }
                (true, format!("applied {}", call.primitive_id), None)
            }
            other => (false, format!("unhandled {other}"), None),
        };

        log.push(HostInvokeRecord {
            primitive_id: call.primitive_id.clone(),
            scene_id: call.scene_id.clone(),
            rev: call.rev,
            ok,
        });
        drop(log);
        drop(scenes);

        if let Some(ev) = emit_event {
            self.push_event(ev);
        }

        let open = self.open_scenes.lock().expect("scenes").clone();
        UiPrimitiveResult {
            status: if ok { OpStatus::Ok } else { OpStatus::Error },
            summary,
            artifacts: serde_json::json!({
                "open_scenes": open,
                "rev": call.rev,
                "pending_events": self.pending_event_count(),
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

    #[test]
    fn fr_uip_005_form_submit_emits_event() {
        let host = InProcessUiHost::new();
        assert!(matches!(
            host.invoke(&UiPrimitiveCall {
                primitive_id: "surface.open".into(),
                args: serde_json::json!({}),
                scene_id: "sf".into(),
                rev: 1,
            })
            .status,
            OpStatus::Ok
        ));
        assert!(matches!(
            host.invoke(&UiPrimitiveCall {
                primitive_id: "form.submit".into(),
                args: serde_json::json!({"fields": {"a": "1"}}),
                scene_id: "sf".into(),
                rev: 2,
            })
            .status,
            OpStatus::Ok
        ));
        let ev = host.poll_events(0);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].kind, "form.submit");
    }

    /// FR-UIP-005: button/confirm produce ui.event for kernel drain.
    #[test]
    fn fr_uip_005_button_and_confirm_emit_events() {
        let host = InProcessUiHost::new();
        assert!(matches!(
            host.invoke(&UiPrimitiveCall {
                primitive_id: "surface.open".into(),
                args: serde_json::json!({"title": "ask"}),
                scene_id: "s-ev".into(),
                rev: 1,
            })
            .status,
            OpStatus::Ok
        ));
        assert_eq!(host.pending_event_count(), 0);

        let btn = host.invoke(&UiPrimitiveCall {
            primitive_id: "button.action".into(),
            args: serde_json::json!({"action_id": "approve_plan"}),
            scene_id: "s-ev".into(),
            rev: 2,
        });
        assert!(matches!(btn.status, OpStatus::Ok));
        assert_eq!(host.pending_event_count(), 1);

        let conf = host.invoke(&UiPrimitiveCall {
            primitive_id: "confirm.ask".into(),
            args: serde_json::json!({"answer": "yes", "prompt": "run?"}),
            scene_id: "s-ev".into(),
            rev: 3,
        });
        assert!(matches!(conf.status, OpStatus::Ok));
        assert_eq!(host.pending_event_count(), 2);

        let events = host.poll_events(0);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].kind, "button.press");
        assert_eq!(events[0].payload["action_id"], "approve_plan");
        assert_eq!(events[1].kind, "confirm.yes");
        assert_eq!(host.pending_event_count(), 0);
    }
}
