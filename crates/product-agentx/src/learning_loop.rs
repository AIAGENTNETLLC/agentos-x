//! L3 学习闭环（V5.0 `AGENT_BUILD_STANDARD.md:1628` 执行→评估→抽象→精炼）。
//!
//! 这是 AgentX 从 L2（目标驱动）升 L3（自主进化·终极标准）的核心引擎：agent 把每轮
//! 自主执行记成 [`ExecutionTrace`]，评估出值得记住的经验（[`evaluate`]），抽象成可复用
//! 的 Skill（L6.2），并精炼/废弃旧 Skill（L6.2）。目标是「越用越强，不是越用越慢」。
//!
//! 与既有 [`crate::learning`]（evidence→procedural memory 的窄件）协同：本模块负责
//! **执行轨迹**这条来源，`learning::extract_lesson` 那条 evidence 来源仍保留，两者都喂记忆。
//!
//! 本模块只做**纯逻辑**（评估/抽象判定），不调 LLM、不接 daemon 主循环（那是接线 WP，
//! 需真机验）。时间通过显式字段注入，便于确定性单测。
//!
//! 设计原则（V5.0 `:1164`「Skill 越用越强，而非越存越冗余」）：评估**不是**把每次执行
//! 都记下来——干净成功（无失败步）不产生 memorable 信号，避免记忆冗余膨胀。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::self_drive::ReasoningOutcome;
use crate::state_store::StateOpOutcome;

/// 执行结果分类（协议 `'success' | 'failure' | 'partial'`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionResult {
    Success,
    Failure,
    Partial,
}

/// 单步执行记录（V5.0 `ExecutionStep`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ExecutionStep {
    pub step_id: String,
    pub order: u32,
    pub action: String,
    pub duration_ms: u64,
    pub success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_id: Option<String>,
}

/// 完整执行轨迹（V5.0 `ExecutionTrace`）——学习闭环 Step 1（执行）的产物。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ExecutionTrace {
    pub trace_id: String,
    pub task_id: String,
    pub agent_id: String,
    pub steps: Vec<ExecutionStep>,
    pub result: ExecutionResult,
    pub total_time_ms: u64,
    #[serde(default)]
    pub tools_used: Vec<String>,
    #[serde(default)]
    pub skills_used: Vec<String>,
    pub timestamp_ms: u64,
}

impl ExecutionTrace {
    /// 从自主循环每轮 [`ReasoningOutcome`] 建轨迹：采纳 op=成功步、拒绝 op=失败步。
    /// 全采纳=Success、全拒绝=Failure、混合=Partial、空操作=Success（无操作视为干净）。
    pub fn from_reasoning_outcome(
        trace_id: &str,
        task_id: &str,
        agent_id: &str,
        outcome: &ReasoningOutcome,
        total_time_ms: u64,
        timestamp_ms: u64,
    ) -> Self {
        let mut steps = Vec::new();
        let mut order = 0u32;
        for op in &outcome.adopted {
            order += 1;
            steps.push(ExecutionStep {
                step_id: op.op_id.clone(),
                order,
                action: format!("{:?}", op.op_type),
                duration_ms: 0,
                success: true,
                skill_id: None,
            });
        }
        for rej in &outcome.rejected {
            order += 1;
            steps.push(ExecutionStep {
                step_id: rej.op.op_id.clone(),
                order,
                action: format!("{:?}", rej.op.op_type),
                duration_ms: 0,
                success: false,
                skill_id: None,
            });
        }
        let result = match (!outcome.adopted.is_empty(), !outcome.rejected.is_empty()) {
            (true, true) => ExecutionResult::Partial,
            (false, true) => ExecutionResult::Failure,
            _ => ExecutionResult::Success,
        };
        Self {
            trace_id: trace_id.to_string(),
            task_id: task_id.to_string(),
            agent_id: agent_id.to_string(),
            steps,
            result,
            total_time_ms,
            tools_used: vec![],
            skills_used: vec![],
            timestamp_ms,
        }
    }

    /// 从 reasoning cycle 的 StateOp 执行结果建轨迹（L3 接线：让学习闭环消费自驱循环真实产出
    /// `CycleReport`）。`executed` = 各 StateOp 是否 applied·`rejected_count` = 被拒数。
    /// 仍是纯逻辑（不调 LLM）；接进 daemon 自驱主循环那步需真机验。
    pub fn from_cycle_report(
        trace_id: &str,
        task_id: &str,
        agent_id: &str,
        executed: &[StateOpOutcome],
        rejected_count: usize,
        total_time_ms: u64,
        timestamp_ms: u64,
    ) -> Self {
        let mut steps = Vec::new();
        for (i, o) in executed.iter().enumerate() {
            steps.push(ExecutionStep {
                step_id: o.op_id.clone(),
                order: (i as u32) + 1,
                action: o.target.clone(),
                duration_ms: 0,
                success: o.applied,
                skill_id: None,
            });
        }
        let any_applied = executed.iter().any(|o| o.applied);
        let any_failed = executed.iter().any(|o| !o.applied) || rejected_count > 0;
        let result = match (any_applied, any_failed) {
            (true, true) => ExecutionResult::Partial,
            (false, true) => ExecutionResult::Failure,
            _ => ExecutionResult::Success,
        };
        Self {
            trace_id: trace_id.to_string(),
            task_id: task_id.to_string(),
            agent_id: agent_id.to_string(),
            steps,
            result,
            total_time_ms,
            tools_used: Vec::new(),
            skills_used: Vec::new(),
            timestamp_ms,
        }
    }
}

/// 值得记忆的信号类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemorableKind {
    /// 失败教训——避免重复犯错（最高价值）。
    FailureLesson,
    /// 部分失败——标记失败的步。
    PartialFailure,
    /// 优化机会——最终成功但中途有失败步（重试/绕路）。
    OptimizationOpportunity,
}

/// 单条值得记忆的信号（学习闭环 Step 2 标记的 Nudge 触发点）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MemorableSignal {
    pub kind: MemorableKind,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related_step: Option<String>,
}

/// 评估报告（V5.0 `EvaluationReport`）——学习闭环 Step 2（评估）的产物。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EvaluationReport {
    pub trace_id: String,
    pub outcome: ExecutionResult,
    pub failed_steps: Vec<String>,
    pub memorable: Vec<MemorableSignal>,
    pub summary: String,
}

/// Step 2 评估：据执行轨迹判定值得记住的经验（纯函数）。
///
/// 诚实原则（V5.0 `:1164`「越用越强非越存越冗余」）：干净成功（无失败步）**不**产生
/// memorable 信号，避免记忆膨胀。Failure→FailureLesson，Partial→PartialFailure，
/// Success 但中途有失败步→OptimizationOpportunity。
pub fn evaluate(trace: &ExecutionTrace) -> EvaluationReport {
    let failed_steps: Vec<String> = trace
        .steps
        .iter()
        .filter(|s| !s.success)
        .map(|s| s.step_id.clone())
        .collect();

    let mut memorable = Vec::new();
    match trace.result {
        ExecutionResult::Failure => memorable.push(MemorableSignal {
            kind: MemorableKind::FailureLesson,
            detail: format!("task {} 执行失败，{} 步失败", trace.task_id, failed_steps.len()),
            related_step: failed_steps.first().cloned(),
        }),
        ExecutionResult::Partial => {
            for step_id in &failed_steps {
                memorable.push(MemorableSignal {
                    kind: MemorableKind::PartialFailure,
                    detail: format!("step {step_id} 失败（部分成功）"),
                    related_step: Some(step_id.clone()),
                });
            }
        }
        ExecutionResult::Success => {
            if !failed_steps.is_empty() {
                memorable.push(MemorableSignal {
                    kind: MemorableKind::OptimizationOpportunity,
                    detail: format!(
                        "task {} 最终成功，但 {} 步曾失败（可优化）",
                        trace.task_id,
                        failed_steps.len()
                    ),
                    related_step: failed_steps.first().cloned(),
                });
            }
        }
    }

    let summary = format!(
        "{:?}: {} 步, {} 失败, {} 条可记经验",
        trace.result,
        trace.steps.len(),
        failed_steps.len(),
        memorable.len()
    );

    EvaluationReport {
        trace_id: trace.trace_id.clone(),
        outcome: trace.result,
        failed_steps,
        memorable,
        summary,
    }
}

/// 学习闭环 Step 3（抽象）：从干净可复用的成功轨迹抽取一个 Draft `SkillEntity`。
///
/// 复用 `agent-skill` crate 的 SkillEntity 生命周期（**不重建**：精炼/补丁/复用累计走
/// `SkillStore::apply_patch`/`update_metrics`）。诚实约束（V5.0 `:1657` 识别可复用步骤序列
/// + `:1164` 越用越强非越存越冗余）：只在 **干净成功**（result==Success 且每步都成功）
/// 且 **≥2 步**（构成可复用序列）时抽取；失败/部分/单步/中途有失败步 → None（那是教训不是
/// 技能）。产出 `state=Draft`（V5.0 `:1422` 生成 draft、验证通过才 active），
/// `extraction_method=Auto`。`skill_id` 由动作序列哈希派生 → 同序列稳定同 id，便于 dedup
/// 与复用累计。
pub fn extract_skill_from_trace(
    trace: &ExecutionTrace,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<agent_skill::SkillEntity> {
    use agent_skill::{
        SkillCategory, SkillEntity, SkillEvolution, SkillExtractionMethod, SkillIndex,
        SkillMetadata, SkillMetrics, SkillProvenance, SkillState, SkillStep,
    };

    if trace.result != ExecutionResult::Success
        || trace.steps.len() < 2
        || trace.steps.iter().any(|s| !s.success)
    {
        return None;
    }

    let mut hasher = Sha256::new();
    for s in &trace.steps {
        hasher.update(s.action.as_bytes());
        hasher.update(b"|");
    }
    let digest = format!("{:x}", hasher.finalize());
    let skill_id = format!("skill-{}", &digest[..12]);

    let steps: Vec<SkillStep> = trace
        .steps
        .iter()
        .map(|es| SkillStep {
            step_id: es.step_id.clone(),
            order: es.order,
            description: es.action.clone(),
            action: es.action.clone(),
            validation: String::new(),
            fallback: None,
            estimated_time_ms: Some(es.duration_ms),
            critical: false,
        })
        .collect();

    Some(SkillEntity {
        skill_id,
        agent_id: trace.agent_id.clone(),
        name: format!("auto-skill::{}", trace.task_id),
        description: format!(
            "从 task {} 的成功执行自动抽取的 {} 步可复用序列",
            trace.task_id,
            steps.len()
        ),
        version: 1,
        category: SkillCategory::TaskExecution,
        steps,
        preconditions: vec![],
        postconditions: vec![],
        // 新抽取的 draft 尚未经复用验证，指标从零起；复用后由 update_metrics 累计。
        metrics: SkillMetrics {
            success_rate: 0.0,
            usage_count: 0,
            last_used_at: now,
            avg_execution_time_ms: trace.total_time_ms,
            total_executions: 0,
            total_failures: 0,
        },
        provenance: SkillProvenance {
            source_task_ids: vec![trace.task_id.clone()],
            extracted_at: now,
            extraction_method: SkillExtractionMethod::Auto,
            parent_skill_id: None,
        },
        evolution: SkillEvolution {
            patch_history: vec![],
            current_version: 1,
            last_evolved_at: now,
            evolution_score: 0.0,
        },
        state: SkillState::Draft,
        index: SkillIndex {
            semantic_vector: None,
            trigger_keywords: trace.tools_used.clone(),
            scenario_patterns: vec![],
        },
        metadata: SkillMetadata {
            created_at: now,
            updated_at: now,
            created_by: trace.agent_id.clone(),
            tags: vec![],
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(id: &str, applied: bool) -> StateOpOutcome {
        StateOpOutcome {
            op_id: id.to_string(),
            op_type: crate::state_store::StateOpType::Update,
            target: format!("entity.{id}"),
            applied,
            detail: serde_json::json!({}),
        }
    }

    #[test]
    fn from_cycle_report_classifies_and_feeds_evaluate() {
        // 全成功 → Success·无 memorable（干净成功不冗余）
        let ok = ExecutionTrace::from_cycle_report(
            "tr1", "task1", "agent1", &[op("a", true), op("b", true)], 0, 100, 1,
        );
        assert_eq!(ok.result, ExecutionResult::Success);
        assert_eq!(ok.steps.len(), 2);
        assert_eq!(ok.steps[0].step_id, "a");
        assert!(ok.steps[1].success);
        assert!(evaluate(&ok).memorable.is_empty());

        // 部分失败 → Partial·应产 memorable
        let partial = ExecutionTrace::from_cycle_report(
            "tr2", "task1", "agent1", &[op("a", true), op("b", false)], 0, 100, 1,
        );
        assert_eq!(partial.result, ExecutionResult::Partial);
        assert!(!evaluate(&partial).memorable.is_empty());

        // 无执行 + 有被拒 → Failure
        let fail = ExecutionTrace::from_cycle_report("tr3", "task1", "agent1", &[], 2, 100, 1);
        assert_eq!(fail.result, ExecutionResult::Failure);
    }

    fn step(id: &str, order: u32, success: bool) -> ExecutionStep {
        ExecutionStep {
            step_id: id.to_string(),
            order,
            action: format!("action-{id}"),
            duration_ms: 100,
            success,
            skill_id: None,
        }
    }

    fn trace(result: ExecutionResult, steps: Vec<ExecutionStep>) -> ExecutionTrace {
        ExecutionTrace {
            trace_id: "t1".to_string(),
            task_id: "task1".to_string(),
            agent_id: "agent:test".to_string(),
            steps,
            result,
            total_time_ms: 500,
            tools_used: vec!["file.read".to_string()],
            skills_used: vec![],
            timestamp_ms: 1_000,
        }
    }

    #[test]
    fn failure_trace_produces_failure_lesson() {
        // 失败经验最该记（避免重复犯错，V5.0 学习闭环最高价值）。
        let t = trace(ExecutionResult::Failure, vec![step("s1", 1, false)]);
        let report = evaluate(&t);
        assert_eq!(report.outcome, ExecutionResult::Failure);
        assert!(report
            .memorable
            .iter()
            .any(|m| m.kind == MemorableKind::FailureLesson));
    }

    #[test]
    fn partial_trace_flags_failed_steps_and_is_memorable() {
        let t = trace(
            ExecutionResult::Partial,
            vec![step("s1", 1, true), step("s2", 2, false)],
        );
        let report = evaluate(&t);
        assert_eq!(report.failed_steps, vec!["s2".to_string()]);
        assert!(report
            .memorable
            .iter()
            .any(|m| m.kind == MemorableKind::PartialFailure));
    }

    #[test]
    fn clean_success_is_not_memorable() {
        // 干净成功（全步成功）不产生 memorable → 不污染记忆（越用越强非越存越冗余）。
        let t = trace(
            ExecutionResult::Success,
            vec![step("s1", 1, true), step("s2", 2, true)],
        );
        let report = evaluate(&t);
        assert!(report.failed_steps.is_empty());
        assert!(report.memorable.is_empty());
    }

    #[test]
    fn success_with_recovered_failures_is_optimization_opportunity() {
        // 最终成功但中途有失败步（重试/绕路）→ 可优化经验，值得记但不是失败教训。
        let t = trace(
            ExecutionResult::Success,
            vec![step("s1", 1, false), step("s2", 2, true)],
        );
        let report = evaluate(&t);
        assert_eq!(report.outcome, ExecutionResult::Success);
        assert_eq!(report.failed_steps, vec!["s1".to_string()]);
        assert!(report
            .memorable
            .iter()
            .any(|m| m.kind == MemorableKind::OptimizationOpportunity));
        // 不应误标成失败教训。
        assert!(!report
            .memorable
            .iter()
            .any(|m| m.kind == MemorableKind::FailureLesson));
    }

    #[test]
    fn trace_serde_roundtrip() {
        let t = trace(ExecutionResult::Partial, vec![step("s1", 1, true)]);
        let json = serde_json::to_string(&t).unwrap();
        let back: ExecutionTrace = serde_json::from_str(&json).unwrap();
        assert_eq!(t, back);
        // result 线格式为小写 snake（与协议 'success'|'failure'|'partial' 对齐）。
        assert!(json.contains("\"partial\""));
    }

    #[test]
    fn from_reasoning_outcome_maps_adopted_and_rejected() {
        // 自主循环每轮 ReasoningOutcome → ExecutionTrace：采纳=成功步、拒绝=失败步。
        use crate::self_drive::{ReasoningOutcome, RejectedOp, StateOp, StateOpType};
        let outcome = ReasoningOutcome {
            adopted: vec![StateOp::new("op1", StateOpType::Update, "entity.x")],
            rejected: vec![RejectedOp {
                op: StateOp::new("op2", StateOpType::Delete, "entity.y"),
                reason: "forbidden field".to_string(),
            }],
            needs_decision: vec![],
            note: "cycle done".to_string(),
        };
        let t = ExecutionTrace::from_reasoning_outcome("tr1", "task1", "agent:a", &outcome, 250, 2_000);
        assert_eq!(t.steps.len(), 2);
        assert_eq!(t.result, ExecutionResult::Partial); // 有采纳也有拒绝 = 部分
        assert!(t.steps.iter().any(|s| s.step_id == "op1" && s.success));
        assert!(t.steps.iter().any(|s| s.step_id == "op2" && !s.success));
    }

    fn ts(secs: i64) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0).unwrap()
    }

    #[test]
    fn extracts_draft_skill_from_clean_multistep_success() {
        let t = trace(
            ExecutionResult::Success,
            vec![step("s1", 1, true), step("s2", 2, true)],
        );
        let skill = extract_skill_from_trace(&t, ts(1000)).expect("应抽取");
        assert_eq!(skill.state, agent_skill::SkillState::Draft);
        assert_eq!(skill.steps.len(), 2);
        assert_eq!(
            skill.provenance.extraction_method,
            agent_skill::SkillExtractionMethod::Auto
        );
        assert_eq!(skill.provenance.source_task_ids, vec!["task1".to_string()]);
        assert_eq!(skill.agent_id, "agent:test");
    }

    #[test]
    fn no_skill_from_single_step_success() {
        // 单步不构成可复用序列。
        let t = trace(ExecutionResult::Success, vec![step("s1", 1, true)]);
        assert!(extract_skill_from_trace(&t, ts(1000)).is_none());
    }

    #[test]
    fn no_skill_from_failure_trace() {
        let t = trace(
            ExecutionResult::Failure,
            vec![step("s1", 1, false), step("s2", 2, false)],
        );
        assert!(extract_skill_from_trace(&t, ts(1000)).is_none());
    }

    #[test]
    fn no_skill_from_success_with_failed_step() {
        // 中途有失败步 = 非干净可复用序列 → 不抽 skill（那是 OptimizationOpportunity 教训）。
        let t = trace(
            ExecutionResult::Success,
            vec![step("s1", 1, false), step("s2", 2, true)],
        );
        assert!(extract_skill_from_trace(&t, ts(1000)).is_none());
    }

    #[test]
    fn skill_id_stable_for_same_action_sequence() {
        // 同动作序列 → 同 skill_id，便于 dedup 与复用累计（越用越强）。
        let t1 = trace(
            ExecutionResult::Success,
            vec![step("a", 1, true), step("b", 2, true)],
        );
        let t2 = trace(
            ExecutionResult::Success,
            vec![step("a", 1, true), step("b", 2, true)],
        );
        let s1 = extract_skill_from_trace(&t1, ts(1000)).unwrap();
        let s2 = extract_skill_from_trace(&t2, ts(2000)).unwrap();
        assert_eq!(s1.skill_id, s2.skill_id);
    }
}
