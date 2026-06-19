//! F1 多步 LLM Planner。
//!
//! 现有 `DeterministicNaturalLanguagePlanner`（`nl_execution.rs`）永远只产 1 步 plan，
//! 用户复杂请求只能被压成单 capability call —— agent 看起来"想不深"。
//!
//! 本模块提供：
//! - `MultiStepPlanner` trait：plan 入口的通用接口
//! - `RuleBasedMultiStepPlanner`：基于关键词 + 模式识别的多步分解（**零 LLM 依赖**）
//! - `PlanningContext`：包含触发关键词识别 + 风险标记 + 默认 capability_id 选择
//!
//! LLM 驱动版（`LlmDrivenPlanner`）单独迭代——先把规则版做稳，让免费版用户立刻看到
//! 多步 plan，LLM 接通后无缝替换。
//!
//! 设计原则：
//! 1. **跟 demo skill 同结构**：planner 产出的 plan 是 demo skill 步骤的运行时版
//!    （read → analyze → respond 类型的模式被识别为多步）
//! 2. **risk 升级在最后**：写/控制类步骤 `requires_approval: true`，但只读类不阻塞
//! 3. **不依赖 LLM**：所有规则匹配在本地完成，免费版第一步体验不卡 LLM 延迟

use kernel_contracts::{CapabilityPlanStep, NaturalLanguageCapabilityPlan, NaturalLanguageRunInput};
use serde_json::json;

use crate::authz::capability_vocab::{
    AGENTX_CONVERSATION_RUN, AGENTX_HOST_AUDIT, AGENTX_LLM_COMPLETE, AGENTX_RUNTIME_DIAGNOSE,
    AGENTX_SHELL_EXEC,
};

/// 多步 plan 的抽象接口。
pub trait MultiStepPlanner: Send + Sync {
    fn plan(&self, input: &NaturalLanguageRunInput) -> NaturalLanguageCapabilityPlan;
    fn planner_name(&self) -> &'static str;
}

/// 规则驱动的多步 planner。识别 5 种模式产出 2-4 步 plan：
///
/// | 模式 | 触发关键词 | 步骤分解 |
/// |---|---|---|
/// | **summarize_file** | "总结" / "summarize" + 文件路径 | read → llm_summarize → format |
/// | **diagnose_and_act** | "诊断" / "diagnose" / "为什么失败" | diagnose → llm_analyze → propose_fix |
/// | **breakdown_task** | "怎么做" / "step by step" / "拆解" | parse_intent → llm_decompose → render |
/// | **shell_dryrun** | "试试" / "dry-run" / "如果跑" + shell 命令 | parse → classify → llm_predict → report (不真跑) |
/// | **simple_chat** | 任何其他自然语言输入 | llm_complete（单步） |
pub struct RuleBasedMultiStepPlanner;

impl Default for RuleBasedMultiStepPlanner {
    fn default() -> Self {
        Self
    }
}

impl RuleBasedMultiStepPlanner {
    pub fn new() -> Self {
        Self
    }

    fn detect_pattern(input: &str) -> PlanPattern {
        let lower = input.to_ascii_lowercase();

        // summarize_file: 关键词 + 看起来包含路径片段
        let summarize_kw = [
            "总结", "总结一下", "提炼", "summarize", "summary of", "看一下",
        ];
        if summarize_kw.iter().any(|kw| lower.contains(kw))
            && (lower.contains("文件") || lower.contains(".md") || lower.contains(".txt")
                || lower.contains(".json") || lower.contains(".yaml") || lower.contains(".pdf")
                || lower.contains("/") || lower.contains("file"))
        {
            return PlanPattern::SummarizeFile;
        }

        // diagnose_and_act
        let diagnose_kw = [
            "诊断", "为什么失败", "为什么出错", "diagnose", "what went wrong", "debug",
            "这个错误", "this error",
        ];
        if diagnose_kw.iter().any(|kw| lower.contains(kw)) {
            return PlanPattern::DiagnoseAndAct;
        }

        // breakdown_task
        let breakdown_kw = [
            "怎么做", "如何", "拆解", "分解", "step by step", "break down", "how to",
        ];
        if breakdown_kw.iter().any(|kw| lower.contains(kw)) {
            return PlanPattern::BreakdownTask;
        }

        // shell_dryrun (重要：识别明显是 shell 命令的 dry-run 请求)
        let dryrun_kw = ["dry-run", "dry run", "如果跑", "试试", "会怎样", "what if i run", "preview"];
        if dryrun_kw.iter().any(|kw| lower.contains(kw)) {
            return PlanPattern::ShellDryrun;
        }

        PlanPattern::SimpleChat
    }
}

/// 规则识别到的模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanPattern {
    SummarizeFile,
    DiagnoseAndAct,
    BreakdownTask,
    ShellDryrun,
    SimpleChat,
}

impl MultiStepPlanner for RuleBasedMultiStepPlanner {
    fn planner_name(&self) -> &'static str {
        "rule_based_multi_step"
    }

    fn plan(&self, input: &NaturalLanguageRunInput) -> NaturalLanguageCapabilityPlan {
        let pattern = Self::detect_pattern(&input.input);
        let steps = build_steps_for_pattern(pattern, input);
        NaturalLanguageCapabilityPlan {
            run_id: input.run_id.clone(),
            planner: self.planner_name().to_string(),
            steps,
            receipt_refs: vec![],
        }
    }
}

fn build_steps_for_pattern(
    pattern: PlanPattern,
    input: &NaturalLanguageRunInput,
) -> Vec<CapabilityPlanStep> {
    let common_safety = |risk: &str| {
        json!({
            "risk_profile": input.risk_profile,
            "plan_mode": input.plan_mode,
            "approval_requirement": input.approval_requirement,
            "step_risk": risk,
        })
    };

    match pattern {
        PlanPattern::SummarizeFile => vec![
            CapabilityPlanStep {
                step_id: "step_1_read_file".to_string(),
                capability_id: AGENTX_HOST_AUDIT.to_string(),
                action_class: "read_only".to_string(),
                safety_declaration: common_safety("low"),
                params: json!({
                    "natural_language_input": input.input,
                    "intent": "read_target_file",
                }),
                requires_approval: false,
                policy_reason: "host audit read for summarization".to_string(),
            },
            CapabilityPlanStep {
                step_id: "step_2_llm_summarize".to_string(),
                capability_id: AGENTX_LLM_COMPLETE.to_string(),
                action_class: "read_only".to_string(),
                safety_declaration: common_safety("low"),
                params: json!({
                    "prompt_template": "summarize_three_section",
                    "depends_on": ["step_1_read_file"],
                }),
                requires_approval: false,
                policy_reason: "LLM summarization of read content".to_string(),
            },
            CapabilityPlanStep {
                step_id: "step_3_format_output".to_string(),
                capability_id: AGENTX_CONVERSATION_RUN.to_string(),
                action_class: "read_only".to_string(),
                safety_declaration: common_safety("low"),
                params: json!({
                    "format": "markdown",
                    "depends_on": ["step_2_llm_summarize"],
                }),
                requires_approval: false,
                policy_reason: "format LLM output for IM card render".to_string(),
            },
        ],

        PlanPattern::DiagnoseAndAct => vec![
            CapabilityPlanStep {
                step_id: "step_1_diagnose".to_string(),
                capability_id: AGENTX_RUNTIME_DIAGNOSE.to_string(),
                action_class: "read_only".to_string(),
                safety_declaration: common_safety("low"),
                params: json!({
                    "natural_language_input": input.input,
                    "intent": "gather_diagnostic_signal",
                }),
                requires_approval: false,
                policy_reason: "diagnostic read".to_string(),
            },
            CapabilityPlanStep {
                step_id: "step_2_llm_analyze".to_string(),
                capability_id: AGENTX_LLM_COMPLETE.to_string(),
                action_class: "read_only".to_string(),
                safety_declaration: common_safety("low"),
                params: json!({
                    "prompt_template": "diagnose_four_section",
                    "depends_on": ["step_1_diagnose"],
                }),
                requires_approval: false,
                policy_reason: "LLM root-cause analysis".to_string(),
            },
            CapabilityPlanStep {
                step_id: "step_3_propose_fix".to_string(),
                capability_id: AGENTX_CONVERSATION_RUN.to_string(),
                action_class: "read_only".to_string(),
                safety_declaration: common_safety("low"),
                params: json!({
                    "format": "markdown_with_action_buttons",
                    "depends_on": ["step_2_llm_analyze"],
                }),
                requires_approval: false,
                policy_reason: "render fix proposal without executing".to_string(),
            },
        ],

        PlanPattern::BreakdownTask => vec![
            CapabilityPlanStep {
                step_id: "step_1_parse_intent".to_string(),
                capability_id: AGENTX_CONVERSATION_RUN.to_string(),
                action_class: "read_only".to_string(),
                safety_declaration: common_safety("low"),
                params: json!({"intent": "extract_goal_and_constraints"}),
                requires_approval: false,
                policy_reason: "intent parsing".to_string(),
            },
            CapabilityPlanStep {
                step_id: "step_2_llm_decompose".to_string(),
                capability_id: AGENTX_LLM_COMPLETE.to_string(),
                action_class: "read_only".to_string(),
                safety_declaration: common_safety("low"),
                params: json!({
                    "prompt_template": "decompose_3_to_7_steps",
                    "depends_on": ["step_1_parse_intent"],
                }),
                requires_approval: false,
                policy_reason: "LLM task decomposition".to_string(),
            },
            CapabilityPlanStep {
                step_id: "step_3_render_plan".to_string(),
                capability_id: AGENTX_CONVERSATION_RUN.to_string(),
                action_class: "read_only".to_string(),
                safety_declaration: common_safety("low"),
                params: json!({
                    "format": "markdown_numbered_list",
                    "depends_on": ["step_2_llm_decompose"],
                }),
                requires_approval: false,
                policy_reason: "render markdown plan".to_string(),
            },
        ],

        PlanPattern::ShellDryrun => vec![
            CapabilityPlanStep {
                step_id: "step_1_parse_command".to_string(),
                capability_id: AGENTX_CONVERSATION_RUN.to_string(),
                action_class: "read_only".to_string(),
                safety_declaration: common_safety("low"),
                params: json!({"intent": "parse_shell_tokens"}),
                requires_approval: false,
                policy_reason: "parse shell command syntax".to_string(),
            },
            CapabilityPlanStep {
                step_id: "step_2_classify_risk".to_string(),
                capability_id: AGENTX_RUNTIME_DIAGNOSE.to_string(),
                action_class: "read_only".to_string(),
                safety_declaration: common_safety("low"),
                params: json!({
                    "intent": "classify_via_controlled_command_policy",
                    "depends_on": ["step_1_parse_command"],
                }),
                requires_approval: false,
                policy_reason: "policy classification only, no execution".to_string(),
            },
            CapabilityPlanStep {
                step_id: "step_3_llm_predict_effect".to_string(),
                capability_id: AGENTX_LLM_COMPLETE.to_string(),
                action_class: "read_only".to_string(),
                safety_declaration: common_safety("low"),
                params: json!({
                    "prompt_template": "predict_command_side_effects",
                    "depends_on": ["step_2_classify_risk"],
                }),
                requires_approval: false,
                policy_reason: "LLM predicts effects but does not execute".to_string(),
            },
            CapabilityPlanStep {
                step_id: "step_4_render_report".to_string(),
                capability_id: AGENTX_CONVERSATION_RUN.to_string(),
                action_class: "read_only".to_string(),
                safety_declaration: common_safety("low"),
                params: json!({
                    "format": "markdown_with_confirm_prompt",
                    "depends_on": ["step_3_llm_predict_effect"],
                    "explicit_user_confirmation_required_before_real_exec": true,
                }),
                requires_approval: false,
                policy_reason: "dry-run report only, real exec requires separate user-initiated request".to_string(),
            },
        ],

        PlanPattern::SimpleChat => {
            // 单步 LLM completion，保持跟旧 deterministic planner 行为兼容
            let write_like = detect_write_intent(&input.input);
            let capability_id = if input
                .allowed_capabilities
                .iter()
                .any(|c| c == AGENTX_LLM_COMPLETE)
                || input.allowed_capabilities.is_empty()
            {
                AGENTX_LLM_COMPLETE
            } else if input.allowed_capabilities.iter().any(|c| c == AGENTX_SHELL_EXEC) {
                AGENTX_SHELL_EXEC
            } else {
                input
                    .allowed_capabilities
                    .first()
                    .map(String::as_str)
                    .unwrap_or(AGENTX_RUNTIME_DIAGNOSE)
            };
            vec![CapabilityPlanStep {
                step_id: "step_1".to_string(),
                capability_id: capability_id.to_string(),
                action_class: if write_like { "control" } else { "read_only" }.to_string(),
                safety_declaration: common_safety(if write_like { "medium" } else { "low" }),
                params: json!({
                    "natural_language_input": input.input,
                    "context": input.context,
                    "principal": input.principal,
                }),
                requires_approval: write_like,
                policy_reason: if write_like {
                    "write/control natural language task requires IM approval before handler execution"
                } else {
                    "read-only single-step LLM response"
                }
                .to_string(),
            }]
        }
    }
}

/// 检测输入中是否含有"写入/控制"类动词，用于决定 simple_chat 单步是否需要审批。
fn detect_write_intent(input: &str) -> bool {
    let lower = input.to_ascii_lowercase();
    let english = [
        "write", "update", "delete", "remove", "restart", "rotate", "revoke", "dispatch",
        "execute", "run ", "kill",
    ];
    let chinese = [
        "写入", "更新", "删除", "移除", "重启", "轮换", "撤销", "执行", "运行",
    ];
    english.iter().any(|m| lower.contains(m)) || chinese.iter().any(|m| lower.contains(m))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel_contracts::{PrincipalRef, PrincipalType};
    use serde_json::Value;

    fn make_input(text: &str) -> NaturalLanguageRunInput {
        NaturalLanguageRunInput {
            run_id: "run-test".to_string(),
            input: text.to_string(),
            context: Value::Null,
            principal: PrincipalRef::new("agin-test".to_string(), PrincipalType::Agent),
            allowed_capabilities: vec![AGENTX_LLM_COMPLETE.to_string()],
            risk_profile: "moderate".to_string(),
            plan_mode: "auto".to_string(),
            approval_requirement: "auto".to_string(),
        }
    }

    #[test]
    fn detects_summarize_file_pattern() {
        assert_eq!(
            RuleBasedMultiStepPlanner::detect_pattern("总结这个文件 ~/notes.md"),
            PlanPattern::SummarizeFile
        );
        assert_eq!(
            RuleBasedMultiStepPlanner::detect_pattern("summarize the file at /tmp/report.txt"),
            PlanPattern::SummarizeFile
        );
    }

    #[test]
    fn detects_diagnose_pattern() {
        assert_eq!(
            RuleBasedMultiStepPlanner::detect_pattern("诊断一下为什么这次部署失败"),
            PlanPattern::DiagnoseAndAct
        );
        assert_eq!(
            RuleBasedMultiStepPlanner::detect_pattern("diagnose this stack trace"),
            PlanPattern::DiagnoseAndAct
        );
    }

    #[test]
    fn detects_breakdown_pattern() {
        assert_eq!(
            RuleBasedMultiStepPlanner::detect_pattern("怎么做才能完成这个项目"),
            PlanPattern::BreakdownTask
        );
        assert_eq!(
            RuleBasedMultiStepPlanner::detect_pattern("how to deploy a service step by step"),
            PlanPattern::BreakdownTask
        );
    }

    #[test]
    fn detects_shell_dryrun_pattern() {
        assert_eq!(
            RuleBasedMultiStepPlanner::detect_pattern("如果跑 rm -rf /tmp/cache 会怎样"),
            PlanPattern::ShellDryrun
        );
        assert_eq!(
            RuleBasedMultiStepPlanner::detect_pattern("dry-run sudo apt upgrade"),
            PlanPattern::ShellDryrun
        );
    }

    #[test]
    fn unknown_input_falls_back_to_simple_chat() {
        assert_eq!(
            RuleBasedMultiStepPlanner::detect_pattern("你好"),
            PlanPattern::SimpleChat
        );
        assert_eq!(
            RuleBasedMultiStepPlanner::detect_pattern("what's the weather like"),
            PlanPattern::SimpleChat
        );
    }

    #[test]
    fn summarize_file_produces_3_step_plan() {
        let planner = RuleBasedMultiStepPlanner::new();
        let plan = planner.plan(&make_input("总结这个文件 /tmp/report.md"));
        assert_eq!(plan.steps.len(), 3);
        assert_eq!(plan.steps[0].step_id, "step_1_read_file");
        assert_eq!(plan.steps[1].step_id, "step_2_llm_summarize");
        assert_eq!(plan.steps[2].step_id, "step_3_format_output");
        // 全部 read_only，无 approval
        for step in &plan.steps {
            assert_eq!(step.action_class, "read_only");
            assert!(!step.requires_approval);
        }
    }

    #[test]
    fn diagnose_produces_3_step_plan_with_correct_capabilities() {
        let planner = RuleBasedMultiStepPlanner::new();
        let plan = planner.plan(&make_input("诊断为什么 nginx 启动失败"));
        assert_eq!(plan.steps.len(), 3);
        assert_eq!(plan.steps[0].capability_id, AGENTX_RUNTIME_DIAGNOSE);
        assert_eq!(plan.steps[1].capability_id, AGENTX_LLM_COMPLETE);
        assert_eq!(plan.steps[2].capability_id, AGENTX_CONVERSATION_RUN);
    }

    #[test]
    fn breakdown_produces_3_step_plan() {
        let planner = RuleBasedMultiStepPlanner::new();
        let plan = planner.plan(&make_input("怎么做这个 OKR"));
        assert_eq!(plan.steps.len(), 3);
        assert!(plan.steps[0].step_id.contains("parse_intent"));
        assert!(plan.steps[1].step_id.contains("llm_decompose"));
        assert!(plan.steps[2].step_id.contains("render_plan"));
    }

    #[test]
    fn shell_dryrun_produces_4_step_plan_never_executes() {
        let planner = RuleBasedMultiStepPlanner::new();
        let plan = planner.plan(&make_input("如果跑 rm -rf /tmp/cache 会怎样"));
        assert_eq!(plan.steps.len(), 4);
        // 所有步骤都是 read_only —— 永远不真跑 shell
        for step in &plan.steps {
            assert_eq!(
                step.action_class, "read_only",
                "shell_dryrun step '{}' must stay read_only",
                step.step_id
            );
        }
        // 最后一步必须显式要求用户确认才能真跑
        let last = &plan.steps[3];
        assert_eq!(
            last.params["explicit_user_confirmation_required_before_real_exec"]
                .as_bool(),
            Some(true)
        );
    }

    #[test]
    fn simple_chat_single_step() {
        let planner = RuleBasedMultiStepPlanner::new();
        let plan = planner.plan(&make_input("你好"));
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].capability_id, AGENTX_LLM_COMPLETE);
        assert!(!plan.steps[0].requires_approval);
    }

    #[test]
    fn simple_chat_with_write_verb_requires_approval() {
        let planner = RuleBasedMultiStepPlanner::new();
        let plan = planner.plan(&make_input("帮我删除 /tmp/foo"));
        assert_eq!(plan.steps.len(), 1);
        assert!(plan.steps[0].requires_approval);
        assert_eq!(plan.steps[0].action_class, "control");
    }

    #[test]
    fn planner_name_is_stable_for_telemetry() {
        let planner = RuleBasedMultiStepPlanner::new();
        assert_eq!(planner.planner_name(), "rule_based_multi_step");
        // run_id 透传
        let plan = planner.plan(&make_input("test"));
        assert_eq!(plan.run_id, "run-test");
        assert_eq!(plan.planner, "rule_based_multi_step");
    }

    #[test]
    fn all_step_capability_ids_registered_in_vocab() {
        use crate::authz::capability_vocab::is_registered_agentx_capability;
        let planner = RuleBasedMultiStepPlanner::new();
        let inputs = [
            "总结文件 a.md",
            "诊断错误",
            "怎么做这个",
            "dry-run rm",
            "你好",
        ];
        for input in inputs {
            let plan = planner.plan(&make_input(input));
            for step in &plan.steps {
                assert!(
                    is_registered_agentx_capability(&step.capability_id),
                    "step '{}' uses unregistered capability '{}'",
                    step.step_id,
                    step.capability_id,
                );
            }
        }
    }

    #[test]
    fn detect_write_intent_recognizes_chinese_and_english() {
        assert!(detect_write_intent("帮我删除文件"));
        assert!(detect_write_intent("please delete this"));
        assert!(detect_write_intent("execute the script"));
        assert!(!detect_write_intent("总结一下"));
        assert!(!detect_write_intent("show me the status"));
    }
}
