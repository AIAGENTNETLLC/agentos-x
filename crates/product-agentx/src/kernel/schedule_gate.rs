//! FR-GOL-004 — tool side-effects respect goal stop across process.
//! When `goal_id` is present on tool args and goals file marks Stopped, deny.

use super::goal_store::GoalStore;
use std::path::PathBuf;
use std::sync::RwLock;

static GOALS_PATH: RwLock<Option<PathBuf>> = RwLock::new(None);

/// KernelService calls this when binding a goals json path.
pub fn set_goals_path(path: impl Into<PathBuf>) {
    if let Ok(mut g) = GOALS_PATH.write() {
        *g = Some(path.into());
    }
}

pub fn goals_path() -> Option<PathBuf> {
    GOALS_PATH
        .read()
        .ok()
        .and_then(|g| g.clone())
        .or_else(|| std::env::var("AGENTOS_KERNEL_GOALS").ok().map(PathBuf::from))
}

/// FR-GOL-004: if goal_id is absent → allow (legacy tools).
/// If goal unknown → allow (not managed by this store).
/// If terminal Stopped or stop_requested → false.
pub fn may_schedule_goal_id(goal_id: &str) -> bool {
    let gid = goal_id.trim();
    if gid.is_empty() {
        return true;
    }
    let Some(path) = goals_path() else {
        return true;
    };
    if !path.exists() {
        return true;
    }
    let store = GoalStore::load_json(&path);
    match store.get(gid) {
        None => true,
        Some(_) => store.may_schedule_tools(gid),
    }
}

/// Extract goal_id from tool args (common keys).
pub fn goal_id_from_args(args: &serde_json::Value) -> Option<&str> {
    args.get("goal_id")
        .or_else(|| args.get("goalId"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::abi::{GoalSource, TaskTerminal};
    use serde_json::json;

    #[test]
    fn fr_gol_004_schedule_gate_blocks_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("goals.json");
        let mut s = GoalStore::new();
        let g = s.submit("x", GoalSource::Api, 1);
        s.stop(&g.id, "stop").unwrap();
        s.save_json(&path).unwrap();
        set_goals_path(&path);
        assert!(!may_schedule_goal_id(&g.id));
        assert!(may_schedule_goal_id("goal-unknown-xyz"));
        assert!(may_schedule_goal_id(""));
        assert_eq!(goal_id_from_args(&json!({"goal_id": g.id})), Some(g.id.as_str()));
        let _ = TaskTerminal::Stopped {
            reason: "x".into(),
        };
    }
}
