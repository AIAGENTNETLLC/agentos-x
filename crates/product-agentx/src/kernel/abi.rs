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
    /// FR-GOL-002 · FR-TOL-003 — never returns without a terminal.
    pub fn from_agentic_receipt(receipt: &serde_json::Value) -> Self {
        if let Some(t) = receipt.get("task_terminal") {
            if let Ok(parsed) = serde_json::from_value::<TaskTerminal>(t.clone()) {
                return parsed;
            }
        }
        let status = receipt
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        match status {
            "completed" | "success" | "ok" | "done" => Self::Success {
                summary: receipt
                    .get("summary")
                    .or_else(|| receipt.get("reply"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("completed")
                    .to_string(),
            },
            "need_human" | "awaiting_approval" | "l5_review" => Self::NeedHuman {
                approval_id: receipt
                    .get("approval_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("pending")
                    .to_string(),
                reason: receipt
                    .get("reason")
                    .or_else(|| receipt.get("error"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("human approval required")
                    .to_string(),
            },
            "stopped" | "cancelled" | "canceled" => Self::Stopped {
                reason: receipt
                    .get("reason")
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
            "" if receipt.get("error").is_some() => Self::Failed {
                code: "error".into(),
                message: receipt
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("error")
                    .to_string(),
            },
            other if !other.is_empty() => {
                if other.contains("fail") || other.contains("error") {
                    Self::Failed {
                        code: other.into(),
                        message: receipt
                            .get("error")
                            .and_then(|v| v.as_str())
                            .unwrap_or(other)
                            .to_string(),
                    }
                } else {
                    Self::Success {
                        summary: other.to_string(),
                    }
                }
            }
            _ => Self::Success {
                summary: receipt
                    .get("summary")
                    .and_then(|v| v.as_str())
                    .unwrap_or("agentic loop finished")
                    .to_string(),
            },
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
    pub fn from_im_send_args(args: &serde_json::Value) -> Self {
        let conv = args
            .get("conversation_id")
            .or_else(|| args.get("conversationId"))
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
    pub service: String,
    pub version: String,
    pub uptime_ms: u64,
    pub active_goals: usize,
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
