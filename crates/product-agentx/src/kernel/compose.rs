//! On-demand UI compose — FR-CMP-001/002/003 (rule-based v0, no LLM)

use super::abi::UiPrimitiveCall;
use super::primitives::require_primitive;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposePlan {
    pub scene_id: String,
    pub goal_id: String,
    pub steps: Vec<UiPrimitiveCall>,
}

/// FR-CMP-001: goal → ordered primitive plan (not launching a fixed App).
pub fn compose_goal_plan(goal_id: &str, goal_text: &str) -> Result<ComposePlan, String> {
    let scene_id = format!("scene-{goal_id}");
    let lower = goal_text.to_lowercase();
    let mut steps = Vec::new();
    let mut rev = 1u64;

    let push = |steps: &mut Vec<UiPrimitiveCall>, id: &str, args: serde_json::Value, rev: &mut u64| {
        require_primitive(id)?;
        steps.push(UiPrimitiveCall {
            primitive_id: id.into(),
            args,
            scene_id: scene_id.clone(),
            rev: *rev,
        });
        *rev += 1;
        Ok::<(), String>(())
    };

    push(
        &mut steps,
        "surface.open",
        serde_json::json!({ "title": "AgentOS Task" }),
        &mut rev,
    )?;

    if lower.contains("confirm") || lower.contains("确认") || lower.contains("审批") {
        push(
            &mut steps,
            "text.block",
            serde_json::json!({ "content": goal_text, "text": goal_text }),
            &mut rev,
        )?;
        push(
            &mut steps,
            "confirm.ask",
            serde_json::json!({ "id": "c1", "message": goal_text, "answer": "yes" }),
            &mut rev,
        )?;
    } else if lower.contains("markdown") || lower.contains("md ") || lower.contains("文档") {
        push(
            &mut steps,
            "markdown.render",
            serde_json::json!({ "content": goal_text, "text": goal_text }),
            &mut rev,
        )?;
    } else if lower.contains("table") || lower.contains("表格") {
        push(
            &mut steps,
            "table.bind",
            serde_json::json!({
                "columns": ["col_a", "col_b"],
                "rows": [["1", "2"], ["3", "4"]]
            }),
            &mut rev,
        )?;
    } else if lower.contains("list") || lower.contains("列表") || lower.contains("清单") {
        push(
            &mut steps,
            "text.block",
            serde_json::json!({ "content": goal_text, "text": goal_text }),
            &mut rev,
        )?;
        push(
            &mut steps,
            "list.bind",
            serde_json::json!({
                "id": "l1",
                "rows": ["item-1", "item-2", "item-3"]
            }),
            &mut rev,
        )?;
        push(
            &mut steps,
            "button.action",
            serde_json::json!({ "id": "pick", "label": "Select", "action_id": "pick" }),
            &mut rev,
        )?;
    } else if lower.contains("progress") || lower.contains("进度") {
        push(
            &mut steps,
            "text.block",
            serde_json::json!({ "content": goal_text, "text": goal_text }),
            &mut rev,
        )?;
        push(
            &mut steps,
            "progress.set",
            serde_json::json!({ "id": "p1", "value": 0 }),
            &mut rev,
        )?;
        push(
            &mut steps,
            "progress.set",
            serde_json::json!({ "id": "p1", "value": 100 }),
            &mut rev,
        )?;
    } else {
        push(
            &mut steps,
            "text.block",
            serde_json::json!({ "content": goal_text, "text": goal_text }),
            &mut rev,
        )?;
        push(
            &mut steps,
            "button.action",
            serde_json::json!({ "id": "done", "label": "Done", "action_id": "done" }),
            &mut rev,
        )?;
    }

    // FR-CMP-002 dismiss after terminal path is modeled as last step in plan for success path
    push(
        &mut steps,
        "surface.dismiss",
        serde_json::json!({}),
        &mut rev,
    )?;

    Ok(ComposePlan {
        scene_id,
        goal_id: goal_id.into(),
        steps,
    })
}

/// FR-CMP-003 vertical slice: progress goal → open → progress 0→100 → dismiss.
pub fn compose_progress_slice(goal_id: &str) -> Result<ComposePlan, String> {
    compose_goal_plan(goal_id, "show progress of current task")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fr_cmp_001_compose_not_app_launch() {
        let plan = compose_goal_plan("g1", "hello world").unwrap();
        assert_eq!(plan.steps[0].primitive_id, "surface.open");
        assert!(plan
            .steps
            .iter()
            .any(|s| s.primitive_id == "surface.dismiss"));
        assert!(!plan
            .steps
            .iter()
            .any(|s| s.primitive_id.contains("app.launch")));
    }

    #[test]
    fn fr_cmp_003_progress_slice() {
        let plan = compose_progress_slice("g-progress").unwrap();
        let ids: Vec<_> = plan.steps.iter().map(|s| s.primitive_id.as_str()).collect();
        assert!(ids.contains(&"progress.set"));
        assert_eq!(ids.last().copied(), Some("surface.dismiss"));
        // two progress updates 0 and 100
        let prog: Vec<_> = plan
            .steps
            .iter()
            .filter(|s| s.primitive_id == "progress.set")
            .collect();
        assert_eq!(prog.len(), 2);
        assert_eq!(prog[0].args["value"], 0);
        assert_eq!(prog[1].args["value"], 100);
    }

    #[test]
    fn fr_cmp_list_template() {
        let plan = compose_goal_plan("g-list", "show list of tasks").unwrap();
        assert!(plan.steps.iter().any(|s| s.primitive_id == "list.bind"));
    }

    #[test]
    fn all_steps_use_registered_primitives() {
        let plan = compose_goal_plan("g2", "请确认删除").unwrap();
        for s in &plan.steps {
            require_primitive(&s.primitive_id).unwrap();
        }
        assert!(plan
            .steps
            .iter()
            .any(|s| s.primitive_id == "confirm.ask"));
    }
}
