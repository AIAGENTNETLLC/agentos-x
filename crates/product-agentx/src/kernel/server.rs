//! In-process kernel service — FR-KNL-001/004, FR-OBS-001
//! Unix socket optional; tests use in-process path.

use super::abi::{
    Goal, GoalSource, KernelHealth, TaskTerminal, ToolResult,
};
use super::compose::{compose_goal_plan, ComposePlan};
use super::goal_store::GoalStore;
use super::policy::{policy_check, may_execute, PolicyDecision, SubjectKind};
use serde_json::Value;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

pub struct KernelService {
    started: Instant,
    goals: Mutex<GoalStore>,
    version: String,
}

impl KernelService {
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            started: Instant::now(),
            goals: Mutex::new(GoalStore::new()),
            version: version.into(),
        }
    }

    fn goals(&self) -> MutexGuard<'_, GoalStore> {
        self.goals.lock().expect("goal store lock")
    }

    /// FR-KNL-001 / FR-OBS-001
    pub fn health(&self) -> KernelHealth {
        let active = self.goals().active_count();
        KernelHealth {
            ok: true,
            service: "agentos-kernel".into(),
            version: self.version.clone(),
            uptime_ms: self.started.elapsed().as_millis() as u64,
            active_goals: active,
        }
    }

    /// FR-GOL-001
    pub fn submit_goal(&self, text: impl Into<String>, source: GoalSource, now_ms: u64) -> Goal {
        self.goals().submit(text, source, now_ms)
    }

    /// FR-GOL-003
    pub fn goal_status(&self, id: &str) -> Option<Goal> {
        self.goals().get(id).cloned()
    }

    /// Record mandatory terminal — FR-GOL-002
    pub fn complete_goal_with_receipt(
        &self,
        goal_id: &str,
        receipt: &serde_json::Value,
    ) -> Result<Goal, String> {
        let terminal = TaskTerminal::from_agentic_receipt(receipt);
        let mut g = self.goals();
        g.set_terminal(goal_id, terminal)?;
        g.get(goal_id).cloned().ok_or_else(|| "missing".into())
    }

    pub fn set_terminal(&self, goal_id: &str, terminal: TaskTerminal) -> Result<Goal, String> {
        let mut g = self.goals();
        g.set_terminal(goal_id, terminal)?;
        g.get(goal_id).cloned().ok_or_else(|| "missing".into())
    }

    /// FR-CMP-001/003: compose + mark success + dismiss modeled in plan
    pub fn run_compose_progress_slice(
        &self,
        goal_text: &str,
        now_ms: u64,
    ) -> Result<(Goal, ComposePlan), String> {
        let goal = self.submit_goal(goal_text, GoalSource::Api, now_ms);
        let plan = compose_goal_plan(&goal.id, goal_text)?;
        let receipt = serde_json::json!({
            "status": "completed",
            "summary": "progress slice composed and dismissed",
            "compose_steps": plan.steps.len(),
        });
        let goal = self.complete_goal_with_receipt(&goal.id, &receipt)?;
        Ok((goal, plan))
    }

    /// FR-TOL-003 probe for im.send args
    pub fn tool_im_send(&self, args: &serde_json::Value) -> ToolResult {
        ToolResult::from_im_send_args(args)
    }

    /// FR-POL-001/002/003 + FR-TOL-004 — capability gate before tool side effects.
    pub fn policy_check(
        &self,
        subject: SubjectKind,
        capability_id: &str,
        context: &Value,
    ) -> PolicyDecision {
        policy_check(subject, capability_id, context)
    }

    /// Execute im.send only if policy allows (FR-TOL-004).
    pub fn tool_im_send_gated(
        &self,
        args: &Value,
        context: &Value,
    ) -> Result<ToolResult, PolicyDecision> {
        let decision = self.policy_check(SubjectKind::Agent, "im.send", context);
        if !may_execute(&decision) {
            return Err(decision);
        }
        Ok(self.tool_im_send(args))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fr_knl_001_health_ok() {
        let k = KernelService::new("test-1");
        let h = k.health();
        assert!(h.ok);
        assert_eq!(h.service, "agentos-kernel");
        assert_eq!(h.active_goals, 0);
    }

    #[test]
    fn fr_gol_submit_status_terminal() {
        let k = KernelService::new("t");
        let g = k.submit_goal("x", GoalSource::SurfaceCommand, 1);
        let st = k.goal_status(&g.id).unwrap();
        assert!(st.terminal.is_none());
        let done = k
            .complete_goal_with_receipt(&g.id, &json!({"status": "completed", "summary": "ok"}))
            .unwrap();
        assert_eq!(done.terminal.as_ref().unwrap().kind_str(), "success");
        assert_eq!(k.health().active_goals, 0);
    }

    #[test]
    fn fr_cmp_003_e2e_in_process_kernel() {
        let k = KernelService::new("t");
        let (goal, plan) = k
            .run_compose_progress_slice("show progress of current task", 42)
            .unwrap();
        assert_eq!(goal.terminal.as_ref().unwrap().kind_str(), "success");
        assert!(plan.steps.iter().any(|s| s.primitive_id == "progress.set"));
        assert_eq!(
            plan.steps.last().map(|s| s.primitive_id.as_str()),
            Some("surface.dismiss")
        );
    }

    #[test]
    fn fr_tol_im_send_via_kernel() {
        let k = KernelService::new("t");
        let r = k.tool_im_send(&json!({"text": "hi"}));
        assert!(matches!(r.status, crate::kernel::OpStatus::Error));
    }

    #[test]
    fn fr_pol_tol_im_send_gated_sidepath_denied() {
        let k = KernelService::new("t");
        let err = k
            .tool_im_send_gated(
                &json!({"conversation_id": "c1", "text": "x"}),
                &json!({"sidepath": "ssh_direct"}),
            )
            .unwrap_err();
        assert!(matches!(err, crate::kernel::PolicyDecision::Deny { .. }));
    }

    #[test]
    fn fr_pol_tol_im_send_gated_allow_then_validate_args() {
        let k = KernelService::new("t");
        let r = k
            .tool_im_send_gated(
                &json!({"text": "hi"}),
                &json!({"commercial_tier": "l1", "org_seats": 5}),
            )
            .unwrap();
        assert!(matches!(r.status, crate::kernel::OpStatus::Error));
        assert_eq!(
            r.artifacts.get("code").and_then(|v| v.as_str()),
            Some("missing_conversation_id")
        );
    }
}
