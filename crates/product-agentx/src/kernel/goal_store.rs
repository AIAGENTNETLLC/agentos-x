//! Goal store — FR-GOL-001/003/004

use super::abi::{Goal, GoalSource, TaskTerminal};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Default)]
pub struct GoalStore {
    goals: HashMap<String, Goal>,
    created_ms_clock: u64,
    /// FR-GOL-004: stop requested; tool loops should check and refuse new work.
    stop_requested: HashMap<String, String>,
}

impl GoalStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn submit(&mut self, text: impl Into<String>, source: GoalSource, now_ms: u64) -> Goal {
        let id = format!("goal-{}", Uuid::new_v4());
        let goal = Goal {
            id: id.clone(),
            text: text.into(),
            created_at_ms: now_ms,
            source,
            terminal: None,
        };
        self.goals.insert(id, goal.clone());
        self.created_ms_clock = now_ms;
        goal
    }

    pub fn get(&self, id: &str) -> Option<&Goal> {
        self.goals.get(id)
    }

    pub fn set_terminal(&mut self, id: &str, terminal: TaskTerminal) -> Result<&Goal, String> {
        let g = self
            .goals
            .get_mut(id)
            .ok_or_else(|| format!("unknown goal {id}"))?;
        if g.terminal.is_some() {
            return Err(format!("goal {id} already terminal"));
        }
        g.terminal = Some(terminal);
        self.stop_requested.remove(id);
        Ok(g)
    }

    /// FR-GOL-004: stop in-flight goal → TaskTerminal::Stopped; no further scheduling.
    pub fn stop(&mut self, id: &str, reason: impl Into<String>) -> Result<&Goal, String> {
        let reason = reason.into();
        let g = self
            .goals
            .get(id)
            .ok_or_else(|| format!("unknown goal {id}"))?;
        if g.terminal.is_some() {
            return Err(format!("goal {id} already terminal"));
        }
        self.stop_requested.insert(id.to_string(), reason.clone());
        self.set_terminal(
            id,
            TaskTerminal::Stopped {
                reason: if reason.trim().is_empty() {
                    "stopped by operator".into()
                } else {
                    reason
                },
            },
        )
    }

    pub fn is_stop_requested(&self, id: &str) -> bool {
        self.stop_requested.contains_key(id)
            || self
                .goals
                .get(id)
                .and_then(|g| g.terminal.as_ref())
                .map(|t| matches!(t, TaskTerminal::Stopped { .. }))
                .unwrap_or(false)
    }

    /// FR-GOL-004 gate: active goals that are not stop-requested may schedule tools.
    pub fn may_schedule_tools(&self, id: &str) -> bool {
        match self.goals.get(id) {
            Some(g) if g.terminal.is_none() && !self.stop_requested.contains_key(id) => true,
            _ => false,
        }
    }

    pub fn active_count(&self) -> usize {
        self.goals
            .values()
            .filter(|g| g.terminal.is_none())
            .count()
    }

    pub fn list(&self) -> Vec<&Goal> {
        let mut v: Vec<_> = self.goals.values().collect();
        v.sort_by_key(|g| g.created_at_ms);
        v
    }

    /// Workbench list: active first, then recent terminals (FR-SRF-001).
    pub fn list_for_workbench(&self) -> Vec<Goal> {
        let mut active: Vec<_> = self
            .goals
            .values()
            .filter(|g| g.terminal.is_none())
            .cloned()
            .collect();
        let mut done: Vec<_> = self
            .goals
            .values()
            .filter(|g| g.terminal.is_some())
            .cloned()
            .collect();
        active.sort_by_key(|g| g.created_at_ms);
        done.sort_by_key(|g| std::cmp::Reverse(g.created_at_ms));
        active.extend(done);
        active
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fr_gol_001_submit_and_status() {
        let mut s = GoalStore::new();
        let g = s.submit("do thing", GoalSource::SurfaceCommand, 1000);
        assert!(g.id.starts_with("goal-"));
        assert_eq!(s.active_count(), 1);
        s.set_terminal(
            &g.id,
            TaskTerminal::Success {
                summary: "ok".into(),
            },
        )
        .unwrap();
        assert_eq!(s.active_count(), 0);
        assert_eq!(
            s.get(&g.id).unwrap().terminal.as_ref().unwrap().kind_str(),
            "success"
        );
    }

    #[test]
    fn fr_gol_004_stop_sets_stopped_and_blocks_schedule() {
        let mut s = GoalStore::new();
        let g = s.submit("long task", GoalSource::SurfaceCommand, 1);
        assert!(s.may_schedule_tools(&g.id));
        let stopped = s.stop(&g.id, "user cancel").unwrap();
        assert_eq!(stopped.terminal.as_ref().unwrap().kind_str(), "stopped");
        assert!(!s.may_schedule_tools(&g.id));
        assert_eq!(s.active_count(), 0);
        // double stop fails
        assert!(s.stop(&g.id, "again").is_err());
    }
}
