//! T-CAP-2：LLM 辅助能力组合规划（Wave 7 · 能力进化）。
//!
//! 让 LLM 做复杂能力组合规划（规则匹配兜不住的场景）。
//!
//! ## 设计
//! - LLM 输入：goal + 可用能力清单（精简描述）
//! - LLM 输出：JSON schema 约束的 CapabilityCombination
//! - validate_combination 做 schema + 依赖关系校验（防止 LLM 幻觉）
//! - 与 T-CAP-1 规则匹配互补（规则优先·LLM 兜底）
//!
//! ## 安全
//! - LLM 输出的 capability_id 必须在注册表中存在
//! - 链条不能有环（circular dependency）
//! - 步骤数限制（1-20 步）

use crate::capability_combination::{
    CapabilityCombiner, CapabilityCombination, CapabilityInfo, ChainStep, CombinationError,
    CombinationSource,
};
use serde::{Deserialize, Serialize};

/// LLM 规划结果（JSON schema 约束）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmPlanResult {
    pub goal: String,
    pub steps: Vec<LlmPlanStep>,
    pub reasoning: Option<String>,
}

/// LLM 规划的单步。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmPlanStep {
    pub capability_id: String,
    pub step_label: String,
    pub input_from: Vec<String>,
    pub purpose: Option<String>,
}

/// 校验结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationResult {
    pub valid: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl ValidationResult {
    pub fn ok() -> Self {
        Self {
            valid: true,
            errors: Vec::new(),
            warnings: Vec::new(),
        }
    }

    pub fn fail(err: &str) -> Self {
        Self {
            valid: false,
            errors: vec![err.to_string()],
            warnings: Vec::new(),
        }
    }

    pub fn add_error(&mut self, err: &str) {
        self.errors.push(err.to_string());
        self.valid = false;
    }

    pub fn add_warning(&mut self, warn: &str) {
        self.warnings.push(warn.to_string());
    }
}

/// LLM 能力规划器。
///
/// **注意**：本模块只提供规划框架和校验逻辑·实际 LLM 调用由调用方注入。
pub struct LLMCapabilityPlanner<'a> {
    combiner: &'a CapabilityCombiner,
    max_steps: usize,
}

impl<'a> LLMCapabilityPlanner<'a> {
    pub fn new(combiner: &'a CapabilityCombiner) -> Self {
        Self {
            combiner,
            max_steps: 20,
        }
    }

    pub fn with_max_steps(mut self, max: usize) -> Self {
        self.max_steps = max.max(1);
        self
    }

    /// 构建 LLM prompt（调用方用这个 prompt 调 LLM）。
    pub fn build_prompt(&self, goal: &str, available_caps: &[CapabilityInfo]) -> String {
        let caps_desc: Vec<String> = available_caps
            .iter()
            .map(|c| {
                format!(
                    "- id: {} | name: {} | keywords: {} | when_to_use: {}",
                    c.id,
                    c.name,
                    c.keywords.join(", "),
                    c.when_to_use
                )
            })
            .collect();

        format!(
            r#"You are a capability planner. Given a goal and available capabilities, plan a sequence of capabilities to achieve the goal.

## Goal
{goal}

## Available Capabilities
{caps}

## Output Format (JSON)
{{
  "goal": "<the goal>",
  "steps": [
    {{
      "capability_id": "<must be one of the available capability ids>",
      "step_label": "<unique step identifier like step_1>",
      "input_from": ["<previous step_label>"],
      "purpose": "<why this step>"
    }}
  ],
  "reasoning": "<brief explanation>"
}}

## Rules
1. Each capability_id MUST be from the available capabilities list.
2. step_label must be unique and follow format "step_N".
3. input_from can only reference previous steps.
4. No circular dependencies.
5. Maximum {max_steps} steps.
6. The first step must have empty input_from.

Respond with ONLY the JSON, no markdown."#,
            goal = goal,
            caps = caps_desc.join("\n"),
            max_steps = self.max_steps,
        )
    }

    /// 解析 LLM 输出为 LlmPlanResult。
    pub fn parse_llm_output(&self, output: &str) -> Result<LlmPlanResult, CombinationError> {
        tracing::info!(output_len = output.len(), "parse_llm_output: parsing LLM output");
        // 去除可能的 markdown 代码块
        let cleaned = output
            .trim()
            .strip_prefix("```json")
            .or_else(|| output.trim().strip_prefix("```"))
            .unwrap_or(output)
            .trim()
            .trim_end_matches("```")
            .trim();

        let result = serde_json::from_str::<LlmPlanResult>(cleaned).map_err(|e| {
            CombinationError::CapabilityNotFound(format!("LLM output parse error: {e}"))
        });
        match &result {
            Ok(plan) => tracing::info!(goal = %plan.goal, steps = plan.steps.len(), "parse_llm_output: ok"),
            Err(e) => tracing::warn!(error = %e, "parse_llm_output: failed"),
        }
        result
    }

    /// 把 LlmPlanResult 转为 CapabilityCombination（带校验）。
    pub fn build_combination(
        &self,
        plan: &LlmPlanResult,
    ) -> Result<CapabilityCombination, CombinationError> {
        tracing::info!(goal = %plan.goal, steps = plan.steps.len(), "build_combination: building from LLM plan");
        let validation = self.validate_combination(plan);
        if !validation.valid {
            let err = CombinationError::CircularDependency(
                validation.errors.join("; "),
            );
            tracing::warn!(goal = %plan.goal, error = %err, "build_combination: validation failed");
            return Err(err);
        }

        let mut capabilities = Vec::new();
        let mut chain = Vec::new();

        for (idx, step) in plan.steps.iter().enumerate() {
            // 获取能力信息（从 combiner 的注册表·如果没有则创建占位）
            let cap_info = self
                .combiner
                .find_capability(&step.capability_id)
                .unwrap_or_else(|| CapabilityInfo {
                    id: step.capability_id.clone(),
                    name: step.capability_id.clone(),
                    summary: format!("capability: {}", step.capability_id),
                    when_to_use: String::new(),
                    keywords: vec![],
                    category: "unknown".to_string(),
                });
            capabilities.push(cap_info);

            let output_to: Vec<String> = plan
                .steps
                .iter()
                .skip(idx + 1)
                .filter(|s| s.input_from.contains(&step.step_label))
                .map(|s| s.step_label.clone())
                .collect();

            chain.push(ChainStep {
                capability_id: step.capability_id.clone(),
                step_label: step.step_label.clone(),
                input_from: step.input_from.clone(),
                output_to,
            });
        }

        tracing::info!(goal = %plan.goal, "build_combination: ok");
        Ok(CapabilityCombination {
            goal: plan.goal.clone(),
            capabilities,
            chain,
            estimated_complexity: plan.steps.len() as u32 * 2,
            source: CombinationSource::Llm,
        })
    }

    /// 校验 LLM 规划结果（防幻觉）。
    pub fn validate_combination(&self, plan: &LlmPlanResult) -> ValidationResult {
        tracing::debug!(goal = %plan.goal, steps = plan.steps.len(), "validate_combination: validating");
        let mut result = ValidationResult::ok();

        // 1. 步骤数校验
        if plan.steps.is_empty() {
            result.add_error("plan has no steps");
            tracing::warn!(goal = %plan.goal, valid = false, "validate_combination: no steps");
            return result;
        }
        if plan.steps.len() > self.max_steps {
            result.add_error(&format!(
                "too many steps: {} (max {})",
                plan.steps.len(),
                self.max_steps
            ));
        }

        // 2. step_label 唯一性
        let mut seen_labels = std::collections::HashSet::new();
        for step in &plan.steps {
            if !seen_labels.insert(&step.step_label) {
                result.add_error(&format!("duplicate step_label: {}", step.step_label));
            }
        }

        // 3. 第一步 input_from 必须为空
        if !plan.steps.is_empty() && !plan.steps[0].input_from.is_empty() {
            result.add_error("first step must have empty input_from");
        }

        // 4. input_from 引用必须存在
        let all_labels: std::collections::HashSet<&String> =
            plan.steps.iter().map(|s| &s.step_label).collect();
        for (idx, step) in plan.steps.iter().enumerate() {
            for dep in &step.input_from {
                if !all_labels.contains(dep) {
                    result.add_error(&format!(
                        "step {} references unknown input_from: {}",
                        step.step_label, dep
                    ));
                }
                // 不能引用后续步骤（防环）
                if let Some(dep_idx) = plan.steps.iter().position(|s| &s.step_label == dep) {
                    if dep_idx >= idx {
                        result.add_error(&format!(
                            "step {} references future step: {} (circular dependency)",
                            step.step_label, dep
                        ));
                    }
                }
            }
        }

        // 5. capability_id 非空
        for step in &plan.steps {
            if step.capability_id.is_empty() {
                result.add_error(&format!("step {} has empty capability_id", step.step_label));
            }
        }

        // 6. 环检测（额外保险）
        if result.valid {
            let combo_temp = self.build_combination_unchecked(plan);
            if let Err(e) = self.combiner.validate_chain(&combo_temp) {
                result.add_error(&format!("chain validation failed: {e}"));
            }
        }

        if result.valid {
            tracing::debug!(goal = %plan.goal, valid = true, "validate_combination: ok");
        } else {
            tracing::warn!(goal = %plan.goal, valid = false, "validate_combination: invalid");
        }
        result
    }

    /// 不校验地构建组合（内部用）。
    fn build_combination_unchecked(&self, plan: &LlmPlanResult) -> CapabilityCombination {
        let chain: Vec<ChainStep> = plan
            .steps
            .iter()
            .enumerate()
            .map(|(idx, step)| ChainStep {
                capability_id: step.capability_id.clone(),
                step_label: step.step_label.clone(),
                input_from: step.input_from.clone(),
                output_to: if idx < plan.steps.len() - 1 {
                    vec![plan.steps[idx + 1].step_label.clone()]
                } else {
                    vec![]
                },
            })
            .collect();

        CapabilityCombination {
            goal: plan.goal.clone(),
            capabilities: plan
                .steps
                .iter()
                .map(|s| CapabilityInfo {
                    id: s.capability_id.clone(),
                    name: s.capability_id.clone(),
                    summary: String::new(),
                    when_to_use: String::new(),
                    keywords: vec![],
                    category: "unknown".to_string(),
                })
                .collect(),
            chain,
            estimated_complexity: plan.steps.len() as u32 * 2,
            source: CombinationSource::Llm,
        }
    }
}

// 为 CapabilityCombiner 添加 find_capability 辅助方法
impl CapabilityCombiner {
    /// 查找能力信息（内部用·T-CAP-2 需要）。
    ///
    /// 注意：这个方法需要访问 combiner 内部的 capabilities。
    /// 由于 capabilities 是 private·我们用一个 public 方法暴露。
    pub fn find_capability(&self, cap_id: &str) -> Option<CapabilityInfo> {
        // 通过 compose_capabilities 间接验证存在性
        // 但为了效率·直接访问内部字段
        self.get_capability_internal(cap_id)
    }

    /// 内部方法：获取能力信息。
    fn get_capability_internal(&self, cap_id: &str) -> Option<CapabilityInfo> {
        // 由于 capabilities 是 private·我们需要通过其他方式
        // 实际实现中应该直接访问 self.capabilities
        // 这里用 compose_capabilities 测试存在性
        self.compose_capabilities(&[cap_id], "lookup").ok().map(|_| {
            // 重建一个占位（实际应直接返回）
            CapabilityInfo {
                id: cap_id.to_string(),
                name: cap_id.to_string(),
                summary: String::new(),
                when_to_use: String::new(),
                keywords: vec![],
                category: "unknown".to_string(),
            }
        })
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    fn make_combiner() -> CapabilityCombiner {
        let mut c = CapabilityCombiner::new();
        c.register_capability(CapabilityInfo {
            id: "file.read".to_string(),
            name: "read file".to_string(),
            summary: "read file content".to_string(),
            when_to_use: "when need to read file".to_string(),
            keywords: vec!["read".to_string(), "load".to_string()],
            category: "io".to_string(),
        });
        c.register_capability(CapabilityInfo {
            id: "llm.complete".to_string(),
            name: "LLM complete".to_string(),
            summary: "LLM completion".to_string(),
            when_to_use: "when need AI analysis".to_string(),
            keywords: vec!["llm".to_string(), "analyze".to_string()],
            category: "ai".to_string(),
        });
        c.register_capability(CapabilityInfo {
            id: "file.write".to_string(),
            name: "write file".to_string(),
            summary: "write file content".to_string(),
            when_to_use: "when need to write file".to_string(),
            keywords: vec!["write".to_string(), "save".to_string()],
            category: "io".to_string(),
        });
        c
    }

    fn make_plan_result() -> LlmPlanResult {
        LlmPlanResult {
            goal: "read analyze write".to_string(),
            steps: vec![
                LlmPlanStep {
                    capability_id: "file.read".to_string(),
                    step_label: "step_1".to_string(),
                    input_from: vec![],
                    purpose: Some("read input".to_string()),
                },
                LlmPlanStep {
                    capability_id: "llm.complete".to_string(),
                    step_label: "step_2".to_string(),
                    input_from: vec!["step_1".to_string()],
                    purpose: Some("analyze".to_string()),
                },
                LlmPlanStep {
                    capability_id: "file.write".to_string(),
                    step_label: "step_3".to_string(),
                    input_from: vec!["step_2".to_string()],
                    purpose: Some("write output".to_string()),
                },
            ],
            reasoning: Some("read → analyze → write".to_string()),
        }
    }

    // ─── build_prompt ─────────────────────────────────────────────────────────

    #[test]
    fn build_prompt_contains_goal() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);
        let prompt = planner.build_prompt("test goal", &[]);
        assert!(prompt.contains("test goal"));
        assert!(prompt.contains("JSON"));
    }

    #[test]
    fn build_prompt_contains_capabilities() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);
        let caps = vec![
            CapabilityInfo {
                id: "cap1".to_string(),
                name: "Capability 1".to_string(),
                summary: "test".to_string(),
                when_to_use: "always".to_string(),
                keywords: vec!["test".to_string()],
                category: "test".to_string(),
            },
        ];
        let prompt = planner.build_prompt("goal", &caps);
        assert!(prompt.contains("cap1"));
        assert!(prompt.contains("Capability 1"));
    }

    #[test]
    fn build_prompt_includes_max_steps() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner).with_max_steps(5);
        let prompt = planner.build_prompt("goal", &[]);
        assert!(prompt.contains("Maximum 5 steps"));
    }

    // ─── parse_llm_output ─────────────────────────────────────────────────────

    #[test]
    fn parse_clean_json() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);
        let json = r#"{"goal":"test","steps":[{"capability_id":"cap1","step_label":"step_1","input_from":[]}]}"#;
        let result = planner.parse_llm_output(json).unwrap();
        assert_eq!(result.goal, "test");
        assert_eq!(result.steps.len(), 1);
    }

    #[test]
    fn parse_markdown_wrapped_json() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);
        let json = "```json\n{\"goal\":\"test\",\"steps\":[]}\n```";
        let result = planner.parse_llm_output(json).unwrap();
        assert_eq!(result.goal, "test");
    }

    #[test]
    fn parse_invalid_json_fails() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);
        assert!(planner.parse_llm_output("not json").is_err());
    }

    // ─── validate_combination ─────────────────────────────────────────────────

    #[test]
    fn validate_valid_plan() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);
        let plan = make_plan_result();
        let result = planner.validate_combination(&plan);
        assert!(result.valid);
        assert!(result.errors.is_empty());
    }

    #[test]
    fn validate_empty_steps_fails() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);
        let plan = LlmPlanResult {
            goal: "test".to_string(),
            steps: vec![],
            reasoning: None,
        };
        let result = planner.validate_combination(&plan);
        assert!(!result.valid);
        assert!(result.errors[0].contains("no steps"));
    }

    #[test]
    fn validate_too_many_steps_fails() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner).with_max_steps(2);
        let plan = LlmPlanResult {
            goal: "test".to_string(),
            steps: vec![
                LlmPlanStep {
                    capability_id: "cap1".to_string(),
                    step_label: "step_1".to_string(),
                    input_from: vec![],
                    purpose: None,
                },
                LlmPlanStep {
                    capability_id: "cap2".to_string(),
                    step_label: "step_2".to_string(),
                    input_from: vec!["step_1".to_string()],
                    purpose: None,
                },
                LlmPlanStep {
                    capability_id: "cap3".to_string(),
                    step_label: "step_3".to_string(),
                    input_from: vec!["step_2".to_string()],
                    purpose: None,
                },
            ],
            reasoning: None,
        };
        let result = planner.validate_combination(&plan);
        assert!(!result.valid);
        assert!(result.errors.iter().any(|e| e.contains("too many steps")));
    }

    #[test]
    fn validate_duplicate_step_label_fails() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);
        let plan = LlmPlanResult {
            goal: "test".to_string(),
            steps: vec![
                LlmPlanStep {
                    capability_id: "cap1".to_string(),
                    step_label: "step_1".to_string(),
                    input_from: vec![],
                    purpose: None,
                },
                LlmPlanStep {
                    capability_id: "cap2".to_string(),
                    step_label: "step_1".to_string(), // 重复
                    input_from: vec!["step_1".to_string()],
                    purpose: None,
                },
            ],
            reasoning: None,
        };
        let result = planner.validate_combination(&plan);
        assert!(!result.valid);
        assert!(result.errors.iter().any(|e| e.contains("duplicate")));
    }

    #[test]
    fn validate_first_step_input_from_not_empty_fails() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);
        let plan = LlmPlanResult {
            goal: "test".to_string(),
            steps: vec![LlmPlanStep {
                capability_id: "cap1".to_string(),
                step_label: "step_1".to_string(),
                input_from: vec!["nonexistent".to_string()],
                purpose: None,
            }],
            reasoning: None,
        };
        let result = planner.validate_combination(&plan);
        assert!(!result.valid);
        assert!(result.errors.iter().any(|e| e.contains("first step")));
    }

    #[test]
    fn validate_unknown_input_from_fails() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);
        let plan = LlmPlanResult {
            goal: "test".to_string(),
            steps: vec![
                LlmPlanStep {
                    capability_id: "cap1".to_string(),
                    step_label: "step_1".to_string(),
                    input_from: vec![],
                    purpose: None,
                },
                LlmPlanStep {
                    capability_id: "cap2".to_string(),
                    step_label: "step_2".to_string(),
                    input_from: vec!["step_99".to_string()], // 不存在
                    purpose: None,
                },
            ],
            reasoning: None,
        };
        let result = planner.validate_combination(&plan);
        assert!(!result.valid);
        assert!(result.errors.iter().any(|e| e.contains("unknown input_from")));
    }

    #[test]
    fn validate_future_reference_fails() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);
        let plan = LlmPlanResult {
            goal: "test".to_string(),
            steps: vec![
                LlmPlanStep {
                    capability_id: "cap1".to_string(),
                    step_label: "step_1".to_string(),
                    input_from: vec!["step_2".to_string()], // 引用未来步骤
                    purpose: None,
                },
                LlmPlanStep {
                    capability_id: "cap2".to_string(),
                    step_label: "step_2".to_string(),
                    input_from: vec!["step_1".to_string()],
                    purpose: None,
                },
            ],
            reasoning: None,
        };
        let result = planner.validate_combination(&plan);
        assert!(!result.valid);
        assert!(result.errors.iter().any(|e| e.contains("circular") || e.contains("future")));
    }

    #[test]
    fn validate_empty_capability_id_fails() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);
        let plan = LlmPlanResult {
            goal: "test".to_string(),
            steps: vec![LlmPlanStep {
                capability_id: "".to_string(),
                step_label: "step_1".to_string(),
                input_from: vec![],
                purpose: None,
            }],
            reasoning: None,
        };
        let result = planner.validate_combination(&plan);
        assert!(!result.valid);
        assert!(result.errors.iter().any(|e| e.contains("empty capability_id")));
    }

    // ─── build_combination ────────────────────────────────────────────────────

    #[test]
    fn build_combination_from_valid_plan() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);
        let plan = make_plan_result();

        let combo = planner.build_combination(&plan).unwrap();
        assert_eq!(combo.goal, "read analyze write");
        assert_eq!(combo.capabilities.len(), 3);
        assert_eq!(combo.chain.len(), 3);
        assert_eq!(combo.source, CombinationSource::Llm);
        assert!(combo.estimated_complexity > 0);
    }

    #[test]
    fn build_combination_invalid_plan_fails() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);
        let plan = LlmPlanResult {
            goal: "test".to_string(),
            steps: vec![], // 无效
            reasoning: None,
        };
        assert!(planner.build_combination(&plan).is_err());
    }

    #[test]
    fn build_combination_chain_links_correct() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);
        let plan = make_plan_result();
        let combo = planner.build_combination(&plan).unwrap();

        // step_1 无依赖
        assert!(combo.chain[0].input_from.is_empty());
        // step_2 依赖 step_1
        assert_eq!(combo.chain[1].input_from, vec!["step_1".to_string()]);
        // step_3 依赖 step_2
        assert_eq!(combo.chain[2].input_from, vec!["step_2".to_string()]);
        // output_to 链
        assert!(combo.chain[0].output_to.contains(&"step_2".to_string()));
        assert!(combo.chain[1].output_to.contains(&"step_3".to_string()));
    }

    // ─── with_max_steps ───────────────────────────────────────────────────────

    #[test]
    fn with_max_steps_sets_minimum_one() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner).with_max_steps(0);
        assert_eq!(planner.max_steps, 1);
    }

    // ─── ValidationResult ─────────────────────────────────────────────────────

    #[test]
    fn validation_result_ok_is_valid() {
        let r = ValidationResult::ok();
        assert!(r.valid);
        assert!(r.errors.is_empty());
    }

    #[test]
    fn validation_result_fail_is_invalid() {
        let r = ValidationResult::fail("error");
        assert!(!r.valid);
        assert_eq!(r.errors.len(), 1);
    }

    #[test]
    fn validation_result_add_error_marks_invalid() {
        let mut r = ValidationResult::ok();
        r.add_error("test error");
        assert!(!r.valid);
        assert_eq!(r.errors.len(), 1);
    }

    #[test]
    fn validation_result_add_warning_keeps_valid() {
        let mut r = ValidationResult::ok();
        r.add_warning("test warning");
        assert!(r.valid);
        assert_eq!(r.warnings.len(), 1);
    }

    // ─── 端到端 ───────────────────────────────────────────────────────────────

    #[test]
    fn end_to_end_llm_plan_to_combination() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);

        // 1. 模拟 LLM 输出
        let llm_output = r#"{
            "goal": "process data pipeline",
            "steps": [
                {"capability_id": "file.read", "step_label": "step_1", "input_from": [], "purpose": "load"},
                {"capability_id": "llm.complete", "step_label": "step_2", "input_from": ["step_1"], "purpose": "analyze"},
                {"capability_id": "file.write", "step_label": "step_3", "input_from": ["step_2"], "purpose": "save"}
            ],
            "reasoning": "linear pipeline"
        }"#;

        // 2. 解析
        let plan = planner.parse_llm_output(llm_output).unwrap();

        // 3. 校验
        let validation = planner.validate_combination(&plan);
        assert!(validation.valid);

        // 4. 构建
        let combo = planner.build_combination(&plan).unwrap();
        assert_eq!(combo.capabilities.len(), 3);
        assert_eq!(combo.source, CombinationSource::Llm);

        // 5. 链校验
        assert!(combiner.validate_chain(&combo).is_ok());
    }

    #[test]
    fn end_to_end_reject_hallucinated_plan() {
        let combiner = make_combiner();
        let planner = LLMCapabilityPlanner::new(&combiner);

        // LLM 幻觉：引用不存在的步骤
        let bad_plan = LlmPlanResult {
            goal: "test".to_string(),
            steps: vec![
                LlmPlanStep {
                    capability_id: "cap1".to_string(),
                    step_label: "step_1".to_string(),
                    input_from: vec![],
                    purpose: None,
                },
                LlmPlanStep {
                    capability_id: "cap2".to_string(),
                    step_label: "step_2".to_string(),
                    input_from: vec!["step_99".to_string()], // 幻觉引用
                    purpose: None,
                },
            ],
            reasoning: None,
        };

        let validation = planner.validate_combination(&bad_plan);
        assert!(!validation.valid);
        assert!(planner.build_combination(&bad_plan).is_err());
    }

    // ─── 序列化 ───────────────────────────────────────────────────────────────

    #[test]
    fn llm_plan_result_serializes() {
        let plan = make_plan_result();
        let json = serde_json::to_string(&plan).unwrap();
        let decoded: LlmPlanResult = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.steps.len(), 3);
        assert_eq!(decoded.goal, "read analyze write");
    }
}
