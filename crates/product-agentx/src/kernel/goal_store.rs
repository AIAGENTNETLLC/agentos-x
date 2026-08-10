//! Goal store — FR-GOL-001/003

use super::abi::{Goal, GoalSource, TaskTerminal};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Default)]
pub struct GoalStore {
    goals: HashMap<String, Goal>,
    created_ms_clock: u64,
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
        g.terminal = Some(terminal);
        Ok(g)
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
}
