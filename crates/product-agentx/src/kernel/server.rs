//! In-process kernel service — FR-KNL-001/004, FR-OBS-001
//! Unix socket optional; tests use in-process path.

use super::abi::{
    Goal, GoalSource, KernelHealth, TaskTerminal, ToolResult, UiEvent, UiPrimitiveCall,
    UiPrimitiveResult,
};
use super::compose::{compose_goal_plan, ComposePlan};
use super::goal_store::GoalStore;
use super::policy::{
    may_execute, policy_audit_tail, policy_check_audited, PolicyAuditEntry, PolicyDecision,
    SubjectKind,
};
use super::ui_host::{HostInvokeRecord, InProcessUiHost};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

/// FR-CMP-003 shipped result: plan + host apply proof.
#[derive(Debug, Clone)]
pub struct ComposeRunResult {
    pub goal: Goal,
    pub plan: ComposePlan,
    pub applied_steps: usize,
    pub host_log: Vec<HostInvokeRecord>,
    pub open_scenes_after: usize,
    pub events: Vec<UiEvent>,
}

pub struct KernelService {
    started: Instant,
    goals: Mutex<GoalStore>,
    ui: InProcessUiHost,
    version: String,
    /// Optional FR-GOL-005 disk path for workbench persistence.
    goals_path: Option<PathBuf>,
    /// FR-KNL-002 crash marker path + last reason absorbed at start.
    crash_path: Option<PathBuf>,
    last_crash_reason: Mutex<String>,
    recovered_from_crash: bool,
    /// Plans waiting for Cocoa ui-host daemon to render (FR-UIP / CMP).
    pending_ui_plans: Mutex<Vec<ComposePlan>>,
}

impl KernelService {
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            started: Instant::now(),
            goals: Mutex::new(GoalStore::new()),
            ui: InProcessUiHost::new(),
            version: version.into(),
            goals_path: None,
            crash_path: None,
            last_crash_reason: Mutex::new(String::new()),
            recovered_from_crash: false,
            pending_ui_plans: Mutex::new(Vec::new()),
        }
    }

    /// Load/save goals from path (agent storage or runtime dir).
    pub fn with_goals_path(mut self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let store = GoalStore::load_json(&path);
        self.goals = Mutex::new(store);
        super::schedule_gate::set_goals_path(&path);
        self.goals_path = Some(path);
        self
    }

    /// FR-KNL-002: absorb prior crash marker and install path for future panics.
    pub fn with_crash_path(mut self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        if path.exists() {
            if let Ok(s) = std::fs::read_to_string(&path) {
                let reason = s.trim().to_string();
                if !reason.is_empty() {
                    *self.last_crash_reason.lock().expect("crash lock") = reason;
                    self.recovered_from_crash = true;
                }
            }
            let _ = std::fs::remove_file(&path);
        }
        self.crash_path = Some(path);
        self
    }

    /// Write crash marker (call from panic hook).
    pub fn write_crash_marker(path: &std::path::Path, reason: &str) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, reason);
    }

    fn goals(&self) -> MutexGuard<'_, GoalStore> {
        self.goals.lock().expect("goal store lock")
    }

    fn persist_goals(&self) {
        if let Some(path) = &self.goals_path {
            let _ = self.goals().save_json(path);
        }
    }

    /// FR-UIP-003/004 — kernel invokes UI primitive via host.
    pub fn ui_invoke(&self, call: &UiPrimitiveCall) -> UiPrimitiveResult {
        self.ui.invoke(call)
    }

    /// FR-UIP-005 — drain human UI events for kernel decision loop.
    pub fn ui_poll_events(&self, limit: usize) -> Vec<UiEvent> {
        self.ui.poll_events(limit)
    }

    pub fn ui_host(&self) -> &InProcessUiHost {
        &self.ui
    }

    /// FR-KNL-001 / FR-OBS-001 / FR-KNL-003 / FR-KNL-002
    pub fn health(&self) -> KernelHealth {
        let active = self.goals().active_count();
        let last_crash = self
            .last_crash_reason
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        KernelHealth {
            ok: true,
            service: "agentos-kernel".into(),
            version: self.version.clone(),
            uptime_ms: self.started.elapsed().as_millis() as u64,
            active_goals: active,
            process_role: "system_kernel".into(),
            ui_primitives_version: super::primitives::registry_version().into(),
            last_crash_reason: last_crash,
            recovered_from_crash: self.recovered_from_crash,
        }
    }

    /// FR-GOL-001
    pub fn submit_goal(&self, text: impl Into<String>, source: GoalSource, now_ms: u64) -> Goal {
        let g = self.goals().submit(text, source, now_ms);
        self.persist_goals();
        g
    }

    /// FR-GOL-003
    pub fn goal_status(&self, id: &str) -> Option<Goal> {
        self.goals().get(id).cloned()
    }

    /// FR-SRF-001 workbench list
    pub fn goal_list(&self) -> Vec<Goal> {
        self.goals().list_for_workbench()
    }

    /// FR-GOL-004 stop in-flight goal
    pub fn stop_goal(&self, id: &str, reason: impl Into<String>) -> Result<Goal, String> {
        let out = {
            let mut g = self.goals();
            g.stop(id, reason)?;
            g.get(id).cloned().ok_or_else(|| "missing".into())
        };
        self.persist_goals();
        out
    }

    /// FR-GOL-004: tool loops must call before side effects.
    pub fn goal_may_schedule_tools(&self, id: &str) -> bool {
        self.goals().may_schedule_tools(id)
    }

    /// Record mandatory terminal — FR-GOL-002
    pub fn complete_goal_with_receipt(
        &self,
        goal_id: &str,
        receipt: &serde_json::Value,
    ) -> Result<Goal, String> {
        let terminal = TaskTerminal::from_agentic_receipt(receipt);
        let out = {
            let mut g = self.goals();
            g.set_terminal(goal_id, terminal)?;
            g.get(goal_id).cloned().ok_or_else(|| "missing".into())
        };
        self.persist_goals();
        out
    }

    pub fn set_terminal(&self, goal_id: &str, terminal: TaskTerminal) -> Result<Goal, String> {
        let out = {
            let mut g = self.goals();
            g.set_terminal(goal_id, terminal)?;
            g.get(goal_id).cloned().ok_or_else(|| "missing".into())
        };
        self.persist_goals();
        out
    }

    /// Result of compose + real host apply (FR-CMP-001/003).
    pub fn run_compose_progress_slice(
        &self,
        goal_text: &str,
        now_ms: u64,
    ) -> Result<ComposeRunResult, String> {
        let goal = self.submit_goal(goal_text, GoalSource::Api, now_ms);
        if !self.goal_may_schedule_tools(&goal.id) {
            return Err("goal not schedulable".into());
        }
        let plan = compose_goal_plan(&goal.id, goal_text)?;
        // Drive real host path (headless in CI) — not plan-only paper.
        let applied_steps = self.ui.run_plan(&plan.steps)?;
        let events = self.ui.poll_events(0);
        let host_log = self.ui.invoke_log();
        let open_scenes_after = self.ui.open_scene_count();
        // Queue for Cocoa ui-host daemon (visual path); headless already applied.
        self.pending_ui_plans
            .lock()
            .expect("plans")
            .push(plan.clone());
        let receipt = serde_json::json!({
            "status": "completed",
            "summary": format!(
                "progress slice composed applied={applied_steps} events={} open_after={open_scenes_after}",
                events.len()
            ),
            "compose_steps": plan.steps.len(),
            "applied_steps": applied_steps,
            "ui_events": events,
        });
        let goal = self.complete_goal_with_receipt(&goal.id, &receipt)?;
        Ok(ComposeRunResult {
            goal,
            plan,
            applied_steps,
            host_log,
            open_scenes_after,
            events,
        })
    }

    /// FR-UIP: ui-host daemon drains plans to render on AppKit.
    pub fn ui_plans_poll(&self, limit: usize) -> Vec<ComposePlan> {
        let mut q = self.pending_ui_plans.lock().expect("plans");
        if limit == 0 || limit >= q.len() {
            return std::mem::take(&mut *q);
        }
        q.drain(0..limit).collect()
    }

    pub fn ui_plans_pending(&self) -> usize {
        self.pending_ui_plans.lock().expect("plans").len()
    }

    /// FR-GOL-004: stop then refuse further tool scheduling for that id.
    pub fn stop_and_assert_blocked(&self, id: &str, reason: &str) -> Result<Goal, String> {
        let g = self.stop_goal(id, reason)?;
        if self.goal_may_schedule_tools(id) {
            return Err("may_schedule_tools still true after stop".into());
        }
        Ok(g)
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
        policy_check_audited(subject, capability_id, context)
    }

    /// FR-POL-005
    pub fn policy_audit(&self, limit: usize) -> Vec<PolicyAuditEntry> {
        policy_audit_tail(limit)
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

    /// FR-UIP-005 e2e in-process: open surface → button → poll event (no App install).
    pub fn ui_button_event_slice(&self, scene_id: &str, action_id: &str) -> Result<UiEvent, String> {
        let open = self.ui_invoke(&UiPrimitiveCall {
            primitive_id: "surface.open".into(),
            args: serde_json::json!({"title": "kernel-driven"}),
            scene_id: scene_id.into(),
            rev: 1,
        });
        if !matches!(open.status, super::abi::OpStatus::Ok) {
            return Err(open.summary);
        }
        let btn = self.ui_invoke(&UiPrimitiveCall {
            primitive_id: "button.action".into(),
            args: serde_json::json!({"action_id": action_id}),
            scene_id: scene_id.into(),
            rev: 2,
        });
        if !matches!(btn.status, super::abi::OpStatus::Ok) {
            return Err(btn.summary);
        }
        let mut events = self.ui_poll_events(1);
        events
            .pop()
            .ok_or_else(|| "no ui.event after button.action".into())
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
        assert_eq!(h.process_role, "system_kernel");
        assert!(!h.service.to_lowercase().contains("app"));
        assert_eq!(h.active_goals, 0);
        assert!(!h.ui_primitives_version.is_empty());
    }

    #[test]
    fn fr_knl_002_crash_marker_recovered_in_health() {
        let dir = tempfile::tempdir().unwrap();
        let crash = dir.path().join("k.crash");
        KernelService::write_crash_marker(&crash, "simulated panic boom");
        let k = KernelService::new("t").with_crash_path(&crash);
        let h = k.health();
        assert!(h.recovered_from_crash);
        assert!(h.last_crash_reason.contains("boom"));
        assert!(!crash.exists(), "marker consumed on boot");
    }

    #[test]
    fn fr_uip_ui_plans_queue_after_compose() {
        let k = KernelService::new("t");
        assert_eq!(k.ui_plans_pending(), 0);
        let _ = k
            .run_compose_progress_slice("show progress of current task", 1)
            .unwrap();
        assert_eq!(k.ui_plans_pending(), 1);
        let plans = k.ui_plans_poll(0);
        assert_eq!(plans.len(), 1);
        assert!(plans[0].steps.iter().any(|s| s.primitive_id == "progress.set"));
        assert_eq!(k.ui_plans_pending(), 0);
    }

    #[test]
    fn fr_uip_005_kernel_button_event_slice() {
        let k = KernelService::new("t");
        let ev = k
            .ui_button_event_slice("sc-kernel", "go")
            .expect("button event");
        assert_eq!(ev.kind, "button.press");
        assert_eq!(ev.payload["action_id"], "go");
        assert_eq!(ev.scene_id, "sc-kernel");
    }

    #[test]
    fn fr_gol_004_stop_goal_blocks_schedule() {
        let k = KernelService::new("t");
        let g = k.submit_goal("run forever", GoalSource::SurfaceCommand, 1);
        assert!(k.goal_may_schedule_tools(&g.id));
        let st = k.stop_goal(&g.id, "operator stop").unwrap();
        assert_eq!(st.terminal.as_ref().unwrap().kind_str(), "stopped");
        assert!(!k.goal_may_schedule_tools(&g.id));
        let list = k.goal_list();
        assert!(list.iter().any(|x| x.id == g.id));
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
        let run = k
            .run_compose_progress_slice("show progress of current task", 42)
            .unwrap();
        assert_eq!(run.goal.terminal.as_ref().unwrap().kind_str(), "success");
        assert!(run
            .plan
            .steps
            .iter()
            .any(|s| s.primitive_id == "progress.set"));
        assert_eq!(
            run.plan.steps.last().map(|s| s.primitive_id.as_str()),
            Some("surface.dismiss")
        );
        // Not paper: host must have applied every step and dismissed.
        assert_eq!(run.applied_steps, run.plan.steps.len());
        assert!(run.applied_steps >= 3);
        assert!(run
            .host_log
            .iter()
            .any(|r| r.primitive_id == "progress.set" && r.ok));
        assert!(run
            .host_log
            .iter()
            .any(|r| r.primitive_id == "surface.dismiss" && r.ok));
        assert_eq!(run.open_scenes_after, 0);
    }

    #[test]
    fn fr_gol_004_stop_and_assert_blocked() {
        let k = KernelService::new("t");
        let g = k.submit_goal("block me", GoalSource::SurfaceCommand, 1);
        let st = k.stop_and_assert_blocked(&g.id, "test").unwrap();
        assert_eq!(st.terminal.as_ref().unwrap().kind_str(), "stopped");
        assert!(!k.goal_may_schedule_tools(&g.id));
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
