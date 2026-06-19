use kernel_contracts::{
    CapabilityPlanStep, NaturalLanguageCapabilityPlan, NaturalLanguageRunInput, PrincipalRef,
    PrincipalType,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum NaturalLanguageRunStatus {
    Planned,
    ApprovalRequired,
    Completed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NaturalLanguageExecutionReceipt {
    pub run_id: String,
    pub status: NaturalLanguageRunStatus,
    pub original_input: String,
    pub plan_summary: String,
    pub approval_required: bool,
    pub receipt_refs: Vec<String>,
    pub audit_evidence_refs: Vec<String>,
}

pub struct DeterministicNaturalLanguagePlanner;

impl DeterministicNaturalLanguagePlanner {
    pub fn plan(input: NaturalLanguageRunInput) -> NaturalLanguageCapabilityPlan {
        let lower = input.input.to_ascii_lowercase();
        let tokens = lower
            .split(|character: char| !character.is_ascii_alphanumeric())
            .filter(|token| !token.is_empty())
            .collect::<Vec<_>>();
        let english_write_markers = [
            "write", "update", "delete", "remove", "restart", "rotate", "revoke", "dispatch",
            "execute", "run",
        ];
        let chinese_write_markers = [
            "写入", "更新", "删除", "移除", "重启", "轮换", "撤销", "执行", "运行",
        ];
        let write_like = english_write_markers
            .iter()
            .any(|marker| tokens.iter().any(|token| token == marker))
            || chinese_write_markers
                .iter()
                .any(|marker| lower.contains(marker));
        let capability_id = if input
            .allowed_capabilities
            .iter()
            .any(|capability| capability == "agentx.llm.complete")
        {
            "agentx.llm.complete"
        } else {
            input
                .allowed_capabilities
                .first()
                .map(String::as_str)
                .unwrap_or("agentx.read_status")
        };
        NaturalLanguageCapabilityPlan {
            run_id: input.run_id.clone(),
            planner: "deterministic_fixture_planner".to_string(),
            steps: vec![CapabilityPlanStep {
                step_id: "step_1".to_string(),
                capability_id: capability_id.to_string(),
                action_class: if write_like { "control" } else { "read_only" }.to_string(),
                safety_declaration: json!({
                    "risk_profile": input.risk_profile,
                    "plan_mode": input.plan_mode,
                    "approval_requirement": input.approval_requirement,
                }),
                params: json!({
                    "natural_language_input": input.input,
                    "context": input.context,
                    "principal": input.principal,
                }),
                requires_approval: write_like,
                policy_reason: if write_like {
                    "write/control natural language task requires IM approval before handler execution"
                } else {
                    "read-only deterministic plan can execute without approval"
                }
                .to_string(),
            }],
            receipt_refs: vec![],
        }
    }
}

pub struct NaturalLanguageExecutionKernel;

impl NaturalLanguageExecutionKernel {
    /// F1 默认入口：调用多步 planner。
    ///
    /// 复杂请求会分解为 3-4 步（读 → LLM 分析 → 渲染），简单请求仍是 1 步。
    /// 旧 deterministic planner 保留作 `plan_legacy_deterministic` 兼容入口。
    pub fn plan(input: NaturalLanguageRunInput) -> NaturalLanguageCapabilityPlan {
        use crate::planner::{MultiStepPlanner, RuleBasedMultiStepPlanner};
        RuleBasedMultiStepPlanner::new().plan(&input)
    }

    /// 旧单步 planner（保留兼容）。
    #[deprecated(note = "use plan() which dispatches to RuleBasedMultiStepPlanner")]
    pub fn plan_legacy_deterministic(
        input: NaturalLanguageRunInput,
    ) -> NaturalLanguageCapabilityPlan {
        DeterministicNaturalLanguagePlanner::plan(input)
    }

    pub fn execute_read_only_plan(
        original_input: &str,
        plan: &NaturalLanguageCapabilityPlan,
    ) -> NaturalLanguageExecutionReceipt {
        let approval_required = plan.steps.iter().any(|step| step.requires_approval);
        NaturalLanguageExecutionReceipt {
            run_id: plan.run_id.clone(),
            status: if approval_required {
                NaturalLanguageRunStatus::ApprovalRequired
            } else {
                NaturalLanguageRunStatus::Completed
            },
            original_input: original_input.to_string(),
            plan_summary: plan
                .steps
                .iter()
                .map(|step| format!("{}:{}", step.step_id, step.capability_id))
                .collect::<Vec<_>>()
                .join(", "),
            approval_required,
            receipt_refs: vec![format!("receipt:{}", plan.run_id)],
            audit_evidence_refs: vec![format!("audit:{}", plan.run_id)],
        }
    }
}

pub fn fixture_nl_input(run_id: &str, text: &str) -> NaturalLanguageRunInput {
    NaturalLanguageRunInput {
        run_id: run_id.to_string(),
        input: text.to_string(),
        context: json!({}),
        principal: PrincipalRef {
            principal_id: "fixture-human".to_string(),
            principal_type: PrincipalType::Human,
        },
        allowed_capabilities: vec!["agentx.llm.complete".to_string()],
        risk_profile: "low".to_string(),
        plan_mode: "deterministic".to_string(),
        approval_requirement: "auto_for_read_only".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_language_read_only_task_becomes_capability_plan_without_shell() {
        let input = fixture_nl_input("run_read", "show current AgentX runtime status");
        let plan = NaturalLanguageExecutionKernel::plan(input);
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].capability_id, "agentx.llm.complete");
        assert_eq!(plan.steps[0].action_class, "read_only");
        assert!(!plan.steps[0].requires_approval);
        assert_ne!(plan.steps[0].capability_id, "shell");
    }

    #[test]
    fn natural_language_write_like_task_requires_approval() {
        let input = fixture_nl_input("run_write", "rotate provider credential for production");
        let plan = NaturalLanguageExecutionKernel::plan(input);
        assert!(plan.steps[0].requires_approval);
        let receipt = NaturalLanguageExecutionKernel::execute_read_only_plan(
            "rotate provider credential",
            &plan,
        );
        assert_eq!(receipt.status, NaturalLanguageRunStatus::ApprovalRequired);
        assert!(receipt.approval_required);
    }
}
