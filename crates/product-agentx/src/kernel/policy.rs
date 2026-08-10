//! PolicyGate — FR-POL-001/002/003/005, FR-TOL-004
//! Allow | Deny | NeedHuman for kernel capability checks.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    Human,
    Agent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum PolicyDecision {
    Allow,
    Deny { reason: String },
    NeedHuman { reason: String },
}

impl PolicyDecision {
    pub fn is_allow(&self) -> bool {
        matches!(self, Self::Allow)
    }
}

/// FR-POL-001/002/003 default gate used by kernel (not a full commercial billing system).
///
/// Rules (deterministic, fixture-friendly):
/// - Agent must never use human JWT (context.human_jwt present + subject Agent → Deny)
/// - Low commercial tier agent calling office.fapiao.* → Deny (commercial hole)
/// - shell.exec / destructive capabilities without approval_id → NeedHuman
/// - otherwise Allow
pub fn policy_check(
    subject: SubjectKind,
    capability_id: &str,
    context: &Value,
) -> PolicyDecision {
    let cap = capability_id.trim();
    if cap.is_empty() {
        return PolicyDecision::Deny {
            reason: "empty capability_id".into(),
        };
    }

    // FR-POL-001 / FR-IDN-003: agent must not present human JWT as auth.
    if subject == SubjectKind::Agent {
        let has_human_jwt = context
            .get("human_jwt")
            .or_else(|| context.get("human_token"))
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        if has_human_jwt {
            return PolicyDecision::Deny {
                reason: "agent must not authenticate with human JWT".into(),
            };
        }
    }

    // FR-POL-003: commercial tier gate sample (fapiao = paid surface).
    let tier = context
        .get("commercial_tier")
        .or_else(|| context.get("tier"))
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let seats = context
        .get("org_seats")
        .or_else(|| context.get("seats"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if (cap.starts_with("office.fapiao") || cap.starts_with("office.finance"))
        && (tier == "free" || tier == "l0" || seats == 0)
    {
        return PolicyDecision::Deny {
            reason: format!(
                "commercial gate: capability {cap} denied for tier={tier} seats={seats}"
            ),
        };
    }

    // FR-POL-002: high-risk needs human unless approved.
    // Align with agentx_soul::assess_action_risk: ordinary `shell.exec` (echo/ls) is **Low**
    // and must Allow without approval; only destructive shell / explicit high risk needs approval.
    // Callers should pass `action_risk` ("low"|"high") and/or `tool_args` for soul assessment.
    let action_risk = context
        .get("action_risk")
        .and_then(|v| v.as_str())
        .map(|s| s.to_ascii_lowercase());
    let soul_high = context.get("tool_args").map(|tool_args| {
        matches!(
            agentx_soul::security::assess_action_risk(cap, tool_args),
            agentx_soul::security::ActionRisk::High
        )
    });
    let high_risk = match action_risk.as_deref() {
        Some("low") => false,
        Some("high") | Some("critical") => true,
        _ => soul_high.unwrap_or_else(|| {
            // No risk hint: only force human for non-shell high names; shell without
            // tool_args stays conservative High (need args to classify).
            if cap.starts_with("shell.exec") || cap == "shell.powershell" || cap == "repl" {
                true
            } else {
                cap.contains("destructive")
                    || cap.ends_with(".delete_all")
                    || context
                        .get("risk")
                        .and_then(|v| v.as_str())
                        .map(|r| r == "high" || r == "critical")
                        .unwrap_or(false)
            }
        }),
    };
    if high_risk {
        let approved = context
            .get("approval_id")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
            || context
                .get("operator_allows")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
        if !approved {
            return PolicyDecision::NeedHuman {
                reason: format!("capability {cap} requires human approval"),
            };
        }
    }

    // FR-POL-004 sample: explicit sidepath block
    if context
        .get("sidepath")
        .and_then(|v| v.as_str())
        .map(|s| s == "ssh_direct" || s == "unauthorized_loopback")
        .unwrap_or(false)
    {
        return PolicyDecision::Deny {
            reason: "sidepath access denied".into(),
        };
    }

    PolicyDecision::Allow
}

/// Whether a tool/capability may execute under this decision.
pub fn may_execute(decision: &PolicyDecision) -> bool {
    decision.is_allow()
}

/// FR-POL-005 audit record (who / when / capability / result).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyAuditEntry {
    pub ts_ms: u64,
    pub subject: String,
    pub capability_id: String,
    pub decision: String,
    pub reason: Option<String>,
}

static AUDIT_LOG: Mutex<Vec<PolicyAuditEntry>> = Mutex::new(Vec::new());
const AUDIT_CAP: usize = 256;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Record a policy decision (FR-POL-005). Call after `policy_check`.
pub fn policy_audit_record(
    subject: SubjectKind,
    capability_id: &str,
    decision: &PolicyDecision,
) {
    let (kind, reason) = match decision {
        PolicyDecision::Allow => ("allow".into(), None),
        PolicyDecision::Deny { reason } => ("deny".into(), Some(reason.clone())),
        PolicyDecision::NeedHuman { reason } => ("need_human".into(), Some(reason.clone())),
    };
    let entry = PolicyAuditEntry {
        ts_ms: now_ms(),
        subject: format!("{subject:?}").to_ascii_lowercase(),
        capability_id: capability_id.into(),
        decision: kind,
        reason,
    };
    if let Ok(mut log) = AUDIT_LOG.lock() {
        log.push(entry);
        if log.len() > AUDIT_CAP {
            let drop_n = log.len() - AUDIT_CAP;
            log.drain(0..drop_n);
        }
    }
}

/// Snapshot recent audit entries (newest last).
pub fn policy_audit_tail(limit: usize) -> Vec<PolicyAuditEntry> {
    let log = AUDIT_LOG.lock().ok();
    match log {
        Some(l) if limit == 0 || limit >= l.len() => l.clone(),
        Some(l) => l[l.len().saturating_sub(limit)..].to_vec(),
        None => vec![],
    }
}

/// Test helper: clear audit ring.
#[cfg(test)]
pub fn policy_audit_clear_for_test() {
    if let Ok(mut log) = AUDIT_LOG.lock() {
        log.clear();
    }
}

/// policy_check + audit (preferred entry for KernelService).
pub fn policy_check_audited(
    subject: SubjectKind,
    capability_id: &str,
    context: &Value,
) -> PolicyDecision {
    let d = policy_check(subject, capability_id, context);
    policy_audit_record(subject, capability_id, &d);
    d
}

/// FR-POL-002 / FR-TOL-004: when runtime has authorized high-risk execution
/// (`HighActionPlan::Execute` or operator direct), stamp `policy_context.approval_id`
/// so shell.exec / gated tools do not hard-fail with policy_denied.
///
/// Also accepts cloning any existing policy_context and only fills approval_id if empty.
pub fn with_execution_approval(args: &Value, approval_id: impl Into<String>) -> Value {
    let approval_id = approval_id.into();
    let mut out = args.clone();
    let obj = match out.as_object_mut() {
        Some(o) => o,
        None => return out,
    };
    let mut ctx = obj
        .get("policy_context")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(c) = ctx.as_object_mut() {
        let has = c
            .get("approval_id")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        if !has {
            c.insert("approval_id".into(), Value::String(approval_id));
        }
    }
    obj.insert("policy_context".into(), ctx);
    // Top-level convenience for tools that peek approval_id without nesting.
    if obj
        .get("approval_id")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().is_empty())
        .unwrap_or(true)
    {
        if let Some(aid) = obj
            .get("policy_context")
            .and_then(|c| c.get("approval_id"))
            .cloned()
        {
            obj.insert("approval_id".into(), aid);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fr_pol_001_agent_human_jwt_denied() {
        let d = policy_check(
            SubjectKind::Agent,
            "im.send",
            &json!({"human_jwt": "eyJhbGciOi..."}),
        );
        assert!(matches!(d, PolicyDecision::Deny { .. }));
    }

    #[test]
    fn fr_pol_003_fapiao_free_tier_denied() {
        let d = policy_check(
            SubjectKind::Agent,
            "office.fapiao.invoice.receive",
            &json!({"commercial_tier": "free", "org_seats": 1}),
        );
        assert!(matches!(d, PolicyDecision::Deny { .. }));
    }

    #[test]
    fn fr_pol_003_fapiao_paid_allowed() {
        let d = policy_check(
            SubjectKind::Agent,
            "office.fapiao.invoice.receive",
            &json!({"commercial_tier": "l1", "org_seats": 10}),
        );
        assert_eq!(d, PolicyDecision::Allow);
    }

    #[test]
    fn fr_pol_002_shell_low_risk_allows_without_approval() {
        // Ordinary shell (echo) is Low via soul assess — must Allow without approval_id.
        let d = policy_check(
            SubjectKind::Agent,
            "shell.exec",
            &json!({
                "action_risk": "low",
                "tool_args": {"command": "echo hi"}
            }),
        );
        assert_eq!(d, PolicyDecision::Allow);
        // shell_exec only passes tool_args + action_risk from assess — no approval.
        let d_soul_only = policy_check(
            SubjectKind::Agent,
            "shell.exec",
            &json!({"tool_args": {"command": "echo hi"}}),
        );
        assert_eq!(d_soul_only, PolicyDecision::Allow);
    }

    #[test]
    fn fr_pol_002_shell_high_risk_needs_human() {
        let d = policy_check(
            SubjectKind::Agent,
            "shell.exec",
            &json!({
                "action_risk": "high",
                "tool_args": {"command": "rm -rf /"}
            }),
        );
        assert!(matches!(d, PolicyDecision::NeedHuman { .. }));
        let d_soul = policy_check(
            SubjectKind::Agent,
            "shell.exec",
            &json!({"tool_args": {"command": "rm -rf /tmp/x"}}),
        );
        assert!(matches!(d_soul, PolicyDecision::NeedHuman { .. }));
        let d2 = policy_check(
            SubjectKind::Agent,
            "shell.exec",
            &json!({"action_risk": "high", "approval_id": "apr-1"}),
        );
        assert_eq!(d2, PolicyDecision::Allow);
    }

    #[test]
    fn fr_pol_004_sidepath_denied() {
        let d = policy_check(
            SubjectKind::Human,
            "office.dispatch",
            &json!({"sidepath": "ssh_direct"}),
        );
        assert!(matches!(d, PolicyDecision::Deny { .. }));
    }

    #[test]
    fn with_execution_approval_stamps_policy_context() {
        let raw = json!({"command": "echo hi"});
        let stamped = with_execution_approval(&raw, "apr-execute");
        assert_eq!(
            stamped["policy_context"]["approval_id"].as_str(),
            Some("apr-execute")
        );
        let d = policy_check(SubjectKind::Agent, "shell.exec", &stamped["policy_context"]);
        assert_eq!(d, PolicyDecision::Allow);
    }

    #[test]
    fn fr_pol_005_audit_records_decisions() {
        policy_audit_clear_for_test();
        let _ = policy_check_audited(
            SubjectKind::Agent,
            "office.fapiao.x",
            &json!({"commercial_tier": "free", "org_seats": 0}),
        );
        let tail = policy_audit_tail(5);
        assert!(!tail.is_empty());
        assert_eq!(tail.last().unwrap().decision, "deny");
        assert!(tail.last().unwrap().capability_id.contains("fapiao"));
    }
}
