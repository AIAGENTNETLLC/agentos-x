//! Kernel ABI types — FR-KNL-004, FR-GOL-002, FR-TOL-002, FR-UIP-004

use serde::{Deserialize, Serialize};

/// Mandatory task end state — FR-GOL-002 (no silent loop exit).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TaskTerminal {
    Success { summary: String },
    Failed { code: String, message: String },
    NeedHuman {
        approval_id: String,
        reason: String,
    },
    Stopped { reason: String },
}

impl TaskTerminal {
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::Success { .. } => "success",
            Self::Failed { .. } => "failed",
            Self::NeedHuman { .. } => "need_human",
            Self::Stopped { .. } => "stopped",
        }
    }

    /// Map agentic-loop / self-drive receipt JSON onto a mandatory terminal.
    /// FR-GOL-002 — never returns without a terminal.
    ///
    /// Real `run_agentic_loop_with` emits `status: "partial_pending_l5"` when
    /// `pending_decisions` is non-empty (L5 / human gate) — that is **NeedHuman**, not Success.
    pub fn from_agentic_receipt(receipt: &serde_json::Value) -> Self {
        if let Some(t) = receipt.get("task_terminal") {
            if let Ok(parsed) = serde_json::from_value::<TaskTerminal>(t.clone()) {
                return parsed;
            }
        }

        let pending_n = receipt
            .get("pending_decisions_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let has_pending = pending_n > 0
            || receipt
                .get("pending_decisions")
                .and_then(|v| v.as_array())
                .map(|a| !a.is_empty())
                .unwrap_or(false);

        let status = receipt
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("");

        // L5 / human path first (production receipt shape from runtime.rs).
        if status == "partial_pending_l5"
            || status == "need_human"
            || status == "awaiting_approval"
            || status == "l5_review"
            || has_pending
        {
            let approval_id = receipt
                .get("approval_id")
                .and_then(|v| v.as_str())
                .or_else(|| {
                    receipt
                        .get("pending_decisions")
                        .and_then(|v| v.as_array())
                        .and_then(|a| a.first())
                        .and_then(|d| {
                            d.get("id")
                                .or_else(|| d.get("decision_id"))
                                .or_else(|| d.get("approval_id"))
                                .and_then(|x| x.as_str())
                        })
                })
                .unwrap_or("pending_l5")
                .to_string();
            let reason = receipt
                .get("reason")
                .or_else(|| receipt.get("final_text"))
                .and_then(|v| v.as_str())
                .unwrap_or("pending L5 / human approval")
                .to_string();
            return Self::NeedHuman {
                approval_id,
                reason,
            };
        }

        match status {
            "completed" | "success" | "ok" | "done" => Self::Success {
                summary: receipt
                    .get("summary")
                    .or_else(|| receipt.get("final_text"))
                    .or_else(|| receipt.get("reply"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("completed")
                    .to_string(),
            },
            "stopped" | "cancelled" | "canceled" => Self::Stopped {
                reason: receipt
                    .get("reason")
                    .or_else(|| receipt.get("health_trip_reason"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("stopped")
                    .to_string(),
            },
            "llm_not_configured" => Self::Failed {
                code: "llm_not_configured".into(),
                message: receipt
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("llm not configured")
                    .to_string(),
            },
            "" => {
                if let Some(err) = receipt.get("error").and_then(|v| v.as_str()) {
                    Self::Failed {
                        code: "error".into(),
                        message: err.to_string(),
                    }
                } else {
                    // Empty/unknown status is not success (skeptic: no silent Success).
                    Self::Failed {
                        code: "unknown_status".into(),
                        message: "agentic receipt missing status".into(),
                    }
                }
            }
            other if other.contains("fail") || other.contains("error") => Self::Failed {
                code: other.into(),
                message: receipt
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or(other)
                    .to_string(),
            },
            other => Self::Failed {
                code: "unmapped_status".into(),
                message: format!("unmapped agentic status: {other}"),
            },
        }
    }

    /// Stamp `task_terminal` onto a receipt object (mutates in place).
    pub fn attach_to_receipt(receipt: &mut serde_json::Value) {
        let terminal = Self::from_agentic_receipt(receipt);
        if let Ok(v) = serde_json::to_value(&terminal) {
            if let Some(obj) = receipt.as_object_mut() {
                obj.insert("task_terminal".into(), v);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalSource {
    SurfaceCommand,
    SelfDrive,
    Api,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Goal {
    pub id: String,
    pub text: String,
    pub created_at_ms: u64,
    pub source: GoalSource,
    #[serde(default)]
    pub terminal: Option<TaskTerminal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpStatus {
    Ok,
    Warning,
    Error,
}

/// FR-TOL-002 unified tool return.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResult {
    pub status: OpStatus,
    pub summary: String,
    #[serde(default)]
    pub next_actions: Vec<String>,
    #[serde(default)]
    pub artifacts: serde_json::Value,
}

impl ToolResult {
    pub fn ok(summary: impl Into<String>) -> Self {
        Self {
            status: OpStatus::Ok,
            summary: summary.into(),
            next_actions: vec![],
            artifacts: serde_json::json!({}),
        }
    }

    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        let code = code.into();
        let message = message.into();
        Self {
            status: OpStatus::Error,
            summary: format!("{code}: {message}"),
            next_actions: vec![],
            artifacts: serde_json::json!({ "code": code, "message": message }),
        }
    }

    /// FR-TOL-003 — historical bad path: im.send missing conversation_id.
    /// Aligns with tool_executor keys: conversation_id | conversation.
    pub fn from_im_send_args(args: &serde_json::Value) -> Self {
        let conv = args
            .get("conversation_id")
            .or_else(|| args.get("conversationId"))
            .or_else(|| args.get("conversation"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if conv.is_none() {
            return Self {
                status: OpStatus::Error,
                summary: "im.send missing conversation_id".into(),
                next_actions: vec![
                    "Provide conversation_id of the target chat".into(),
                    "List conversations then retry im.send".into(),
                ],
                artifacts: serde_json::json!({ "code": "missing_conversation_id" }),
            };
        }
        let text = args
            .get("text")
            .or_else(|| args.get("content"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if text.trim().is_empty() {
            return Self {
                status: OpStatus::Error,
                summary: "im.send missing text".into(),
                next_actions: vec!["Provide non-empty text body".into()],
                artifacts: serde_json::json!({ "code": "missing_text" }),
            };
        }
        Self::ok(format!("im.send accepted for conversation {}", conv.unwrap()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KernelHealth {
    pub ok: bool,
    /// Always `agentos-kernel` — FR-KNL-003 not "Agent App".
    pub service: String,
    pub version: String,
    pub uptime_ms: u64,
    pub active_goals: usize,
    /// FR-KNL-001 process role tag for Surface/settings.
    #[serde(default = "kernel_role_default")]
    pub process_role: String,
    /// FR-UIP-006 registry version from ui_primitives.json
    #[serde(default)]
    pub ui_primitives_version: String,
    /// FR-KNL-002 last crash reason if recovered (empty if clean).
    #[serde(default)]
    pub last_crash_reason: String,
    /// FR-KNL-002: true if we loaded a prior crash marker this boot.
    #[serde(default)]
    pub recovered_from_crash: bool,
}

fn kernel_role_default() -> String {
    "system_kernel".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiPrimitiveCall {
    pub primitive_id: String,
    pub args: serde_json::Value,
    pub scene_id: String,
    pub rev: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiPrimitiveResult {
    pub status: OpStatus,
    pub summary: String,
    #[serde(default)]
    pub artifacts: serde_json::Value,
    #[serde(default)]
    pub next_actions: Vec<String>,
}

/// FR-UIP-005: human action on a primitive surface → kernel continues decision.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UiEvent {
    pub event_id: String,
    pub scene_id: String,
    /// e.g. button.press | confirm.yes | confirm.no | input.submit
    pub kind: String,
    pub primitive_id: String,
    #[serde(default)]
    pub payload: serde_json::Value,
    pub rev: u64,
}

/// FR-DRV-002 — no LLM when no active goal and no fired triggers.
pub fn should_call_llm_for_self_drive(active_goals: usize, fired_triggers: usize) -> bool {
    active_goals > 0 || fired_triggers > 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fr_gol_002_terminal_from_receipt_success() {
        let r = json!({"status": "completed", "summary": "done work"});
        let t = TaskTerminal::from_agentic_receipt(&r);
        assert_eq!(t.kind_str(), "success");
        match t {
            TaskTerminal::Success { summary } => assert!(summary.contains("done")),
            _ => panic!("expected success"),
        }
    }

    #[test]
    fn fr_gol_002_terminal_from_llm_not_configured() {
        let r = json!({"status": "llm_not_configured", "error": "no key"});
        let t = TaskTerminal::from_agentic_receipt(&r);
        assert_eq!(t.kind_str(), "failed");
    }

    /// Real run_agentic_loop_with shape when pending_decisions non-empty.
    #[test]
    fn fr_gol_002_partial_pending_l5_is_need_human_not_success() {
        let r = json!({
            "status": "partial_pending_l5",
            "pending_decisions_count": 1,
            "pending_decisions": [{"id": "dec-42", "risk": "high"}],
            "final_text": "waiting approval",
            "tool_turns": 2
        });
        let t = TaskTerminal::from_agentic_receipt(&r);
        assert_eq!(t.kind_str(), "need_human");
        match t {
            TaskTerminal::NeedHuman {
                approval_id,
                reason,
            } => {
                assert_eq!(approval_id, "dec-42");
                assert!(reason.contains("waiting") || reason.contains("approval"));
            }
            other => panic!("expected NeedHuman, got {other:?}"),
        }
    }

    #[test]
    fn fr_gol_002_empty_status_not_success() {
        let r = json!({"summary": "oops"});
        let t = TaskTerminal::from_agentic_receipt(&r);
        assert_eq!(t.kind_str(), "failed");
    }

    #[test]
    fn fr_gol_002_llm_error_is_failed_with_attach() {
        let mut r = json!({
            "status": "llm_error",
            "error": "timeout talking to provider",
            "tool_turns": 1
        });
        TaskTerminal::attach_to_receipt(&mut r);
        let t = TaskTerminal::from_agentic_receipt(&r);
        assert_eq!(t.kind_str(), "failed");
        assert!(r.get("task_terminal").is_some());
        match t {
            TaskTerminal::Failed { code, message } => {
                assert!(code.contains("llm_error") || code.contains("error") || code == "unmapped_status" || message.contains("timeout") || message.contains("llm_error"));
            }
            other => panic!("expected Failed, got {other:?}"),
        }
    }

    #[test]
    fn fr_gol_002_attach_to_receipt_stamps_field() {
        let mut r = json!({
            "status": "partial_pending_l5",
            "pending_decisions": [{"decision_id": "x9"}],
            "pending_decisions_count": 1
        });
        TaskTerminal::attach_to_receipt(&mut r);
        assert!(r.get("task_terminal").is_some());
        let t = TaskTerminal::from_agentic_receipt(&r);
        assert_eq!(t.kind_str(), "need_human");
    }

    #[test]
    fn fr_tol_003_im_send_missing_conversation_id() {
        let r = ToolResult::from_im_send_args(&json!({"text": "hi"}));
        assert_eq!(r.status, OpStatus::Error);
        assert!(r.summary.contains("conversation_id"));
        assert!(!r.next_actions.is_empty());
        assert_eq!(
            r.artifacts.get("code").and_then(|v| v.as_str()),
            Some("missing_conversation_id")
        );
    }

    #[test]
    fn fr_tol_003_im_send_ok_with_conversation() {
        let r = ToolResult::from_im_send_args(&json!({
            "conversation_id": "c1",
            "text": "hello"
        }));
        assert_eq!(r.status, OpStatus::Ok);
    }

    #[test]
    fn fr_drv_002_no_llm_without_goal_or_trigger() {
        assert!(!should_call_llm_for_self_drive(0, 0));
        assert!(should_call_llm_for_self_drive(1, 0));
        assert!(should_call_llm_for_self_drive(0, 1));
    }

    #[test]
    fn task_terminal_roundtrip_json() {
        let t = TaskTerminal::NeedHuman {
            approval_id: "a1".into(),
            reason: "risk".into(),
        };
        let v = serde_json::to_value(&t).unwrap();
        let back: TaskTerminal = serde_json::from_value(v).unwrap();
        assert_eq!(back, t);
    }
}
