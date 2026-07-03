//! L3 自我监控（V5.0 `AGENT_BUILD_STANDARD.md:636` 状态监控：检测异常、主动修复、预防风险）。
//!
//! 与 [`crate::watchdog`] 互补：watchdog 管**进程级**异常（崩溃→重启→backoff，即 auto_repair
//! 的进程半边）；本模块管**行为级**异常——对 agent 自己的执行轨迹（[`crate::learning_loop::ExecutionTrace`]）
//! 做异常检测（失败率上升、同一步反复失败），产出风险预防信号供自主循环据此调整或上报。
//!
//! 纯逻辑、可确定性单测；不调 LLM、不接 daemon 主循环（接线是后续 WP，需真机验）。
//!
//! 诚实约束：样本不足（< `min_samples`）不报异常，避免小数据误判（V5.0 `:230` 频繁启停才触发风控）。

use std::collections::HashMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::learning_loop::{ExecutionResult, ExecutionTrace};

/// 异常严重度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnomalySeverity {
    Low,
    Medium,
    High,
}

/// 异常类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnomalyKind {
    /// 近窗失败率超阈值。
    HighFailureRate,
    /// 同一步在多条轨迹反复失败。
    RecurringFailure,
}

/// D-12：结构化建议动作（让 self_monitor 异常真闭环到 PlanConstraints）。
/// 旧 `Anomaly.suggested_action: String` 保留兼容（人类可读描述）；
/// `suggested_action_structured` 供 runtime 确定性映射到 PlanConstraints 字段。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SuggestedAction {
    /// 降低风险预算（`risk_budget` 降到 Medium·中高都需 L5 审查）。
    ReduceRiskBudget,
    /// 所有 op 都需 L5 审查（`require_l5_review = true`）。
    RequireL5Review,
    /// 封锁某 step/op id（`blocked_steps` 追加 step_id）。
    BlockStep { step_id: String },
}

/// 检测到的异常 + 建议动作（供自主循环做风险预防/主动修复）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Anomaly {
    pub kind: AnomalyKind,
    pub severity: AnomalySeverity,
    pub detail: String,
    /// 旧字段：人类可读建议（兼容·保留）。
    pub suggested_action: String,
    /// D-12：结构化建议（供 runtime 确定性映射到 PlanConstraints）。
    pub suggested_action_structured: SuggestedAction,
}

/// 自我监控阈值配置。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SelfMonitorConfig {
    /// 触发 HighFailureRate 的失败率阈值（默认 0.5）。
    pub failure_rate_threshold: f64,
    /// 报异常所需的最小样本数（默认 5，样本不足不误判）。
    pub min_samples: usize,
    /// 同一步失败达此次数即报 RecurringFailure（默认 3）。
    pub recurrence_threshold: usize,
}

impl Default for SelfMonitorConfig {
    fn default() -> Self {
        Self {
            failure_rate_threshold: 0.5,
            min_samples: 5,
            recurrence_threshold: 3,
        }
    }
}

/// L3 自我监控：对近窗执行轨迹做行为异常检测（纯函数）。
///
/// 检测两类异常：① 失败率超阈值（HighFailureRate，整体健康度滑坡）；② 同一步反复失败
/// （RecurringFailure，即便整体失败率不高也预警，因为它会继续复发）。样本不足直接返回空，
/// 避免小数据误判。
pub fn detect_anomalies(traces: &[ExecutionTrace], config: &SelfMonitorConfig) -> Vec<Anomaly> {
    let mut anomalies = Vec::new();
    if traces.len() < config.min_samples {
        return anomalies;
    }

    // ① 失败率
    let failures = traces
        .iter()
        .filter(|t| t.result == ExecutionResult::Failure)
        .count();
    let failure_rate = failures as f64 / traces.len() as f64;
    if failure_rate > config.failure_rate_threshold {
        let severity = if failure_rate >= 0.75 {
            AnomalySeverity::High
        } else {
            AnomalySeverity::Medium
        };
        // D-12：结构化建议按严重度分诊——High 升级 L5 全审查；Medium 降风险预算（中高都进 needs_decision）。
        let suggested_action_structured = match severity {
            AnomalySeverity::High => SuggestedAction::RequireL5Review,
            AnomalySeverity::Medium => SuggestedAction::ReduceRiskBudget,
            AnomalySeverity::Low => SuggestedAction::ReduceRiskBudget,
        };
        anomalies.push(Anomaly {
            kind: AnomalyKind::HighFailureRate,
            severity,
            detail: format!(
                "近 {} 条轨迹失败率 {:.0}%（{}/{}），超阈值 {:.0}%",
                traces.len(),
                failure_rate * 100.0,
                failures,
                traces.len(),
                config.failure_rate_threshold * 100.0
            ),
            suggested_action: "暂停高风险自主操作并升级 L5 决策审查".to_string(),
            suggested_action_structured,
        });
    }

    // ② 同一步反复失败
    let mut step_failures: HashMap<String, usize> = HashMap::new();
    for t in traces {
        for s in &t.steps {
            if !s.success {
                *step_failures.entry(s.step_id.clone()).or_insert(0) += 1;
            }
        }
    }
    let mut recurring: Vec<(String, usize)> = step_failures
        .into_iter()
        .filter(|(_, c)| *c >= config.recurrence_threshold)
        .collect();
    recurring.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (step_id, count) in recurring {
        anomalies.push(Anomaly {
            kind: AnomalyKind::RecurringFailure,
            severity: AnomalySeverity::Medium,
            detail: format!("步骤 {step_id} 在近窗反复失败 {count} 次"),
            suggested_action: format!("针对 {step_id} 提取修复 Skill 或调整计划，预防复发"),
            // D-12：结构化建议 = 封锁反复失败的 step，下一轮 planning 会被 PlanConstraints.blocked_steps 拒绝。
            suggested_action_structured: SuggestedAction::BlockStep {
                step_id: step_id.clone(),
            },
        });
    }

    anomalies
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::learning_loop::{ExecutionResult, ExecutionStep, ExecutionTrace};

    fn trace_with(result: ExecutionResult, failed_step: Option<&str>) -> ExecutionTrace {
        let steps = match failed_step {
            Some(id) => vec![ExecutionStep {
                step_id: id.to_string(),
                order: 1,
                action: format!("action-{id}"),
                duration_ms: 10,
                success: false,
                skill_id: None,
            }],
            None => vec![ExecutionStep {
                step_id: "ok".to_string(),
                order: 1,
                action: "action-ok".to_string(),
                duration_ms: 10,
                success: true,
                skill_id: None,
            }],
        };
        ExecutionTrace {
            trace_id: "t".to_string(),
            task_id: "task".to_string(),
            agent_id: "agent:test".to_string(),
            steps,
            result,
            total_time_ms: 10,
            tools_used: vec![],
            skills_used: vec![],
            timestamp_ms: 0,
        }
    }

    #[test]
    fn healthy_traces_produce_no_anomaly() {
        let traces: Vec<_> = (0..10).map(|_| trace_with(ExecutionResult::Success, None)).collect();
        assert!(detect_anomalies(&traces, &SelfMonitorConfig::default()).is_empty());
    }

    #[test]
    fn high_failure_rate_is_detected() {
        // 8/10 失败 → 超默认 0.5 阈值 → High 异常。
        let mut traces: Vec<_> = (0..8).map(|_| trace_with(ExecutionResult::Failure, Some("s1"))).collect();
        traces.extend((0..2).map(|_| trace_with(ExecutionResult::Success, None)));
        let anomalies = detect_anomalies(&traces, &SelfMonitorConfig::default());
        assert!(anomalies.iter().any(|a| a.kind == AnomalyKind::HighFailureRate
            && a.severity == AnomalySeverity::High));
    }

    #[test]
    fn below_min_samples_no_anomaly() {
        // 仅 2 条全失败，但样本 < min_samples(默认5) → 不误判。
        let traces: Vec<_> = (0..2).map(|_| trace_with(ExecutionResult::Failure, Some("s1"))).collect();
        assert!(detect_anomalies(&traces, &SelfMonitorConfig::default()).is_empty());
    }

    #[test]
    fn recurring_failed_step_is_detected() {
        // 同一步 s9 在多条轨迹反复失败 → RecurringFailure（即便整体失败率不高也要预警）。
        let mut traces: Vec<_> = (0..3).map(|_| trace_with(ExecutionResult::Partial, Some("s9"))).collect();
        traces.extend((0..7).map(|_| trace_with(ExecutionResult::Success, None)));
        let anomalies = detect_anomalies(&traces, &SelfMonitorConfig::default());
        assert!(anomalies.iter().any(|a| a.kind == AnomalyKind::RecurringFailure
            && a.detail.contains("s9")));
    }

    #[test]
    fn anomaly_serde_roundtrip() {
        let traces: Vec<_> = (0..6).map(|_| trace_with(ExecutionResult::Failure, Some("s1"))).collect();
        let anomalies = detect_anomalies(&traces, &SelfMonitorConfig::default());
        let json = serde_json::to_string(&anomalies).unwrap();
        let back: Vec<Anomaly> = serde_json::from_str(&json).unwrap();
        assert_eq!(anomalies, back);
        assert!(json.contains("high_failure_rate"));
    }

    // ===== D-12：结构化 suggested_action 闭环测试 =====

    #[test]
    fn d12_high_failure_rate_high_severity_yields_require_l5_review() {
        // 8/10 失败 → failure_rate=0.8 ≥ 0.75 → High → RequireL5Review
        let mut traces: Vec<_> = (0..8).map(|_| trace_with(ExecutionResult::Failure, Some("s1"))).collect();
        traces.extend((0..2).map(|_| trace_with(ExecutionResult::Success, None)));
        let anomalies = detect_anomalies(&traces, &SelfMonitorConfig::default());
        let hfr = anomalies
            .iter()
            .find(|a| a.kind == AnomalyKind::HighFailureRate && a.severity == AnomalySeverity::High)
            .expect("expected High severity HighFailureRate anomaly");
        assert_eq!(
            hfr.suggested_action_structured,
            SuggestedAction::RequireL5Review
        );
    }

    #[test]
    fn d12_high_failure_rate_medium_severity_yields_reduce_risk_budget() {
        // 6/10 失败 → failure_rate=0.6 > 0.5 但 < 0.75 → Medium → ReduceRiskBudget
        let mut traces: Vec<_> = (0..6).map(|_| trace_with(ExecutionResult::Failure, Some("s1"))).collect();
        traces.extend((0..4).map(|_| trace_with(ExecutionResult::Success, None)));
        let anomalies = detect_anomalies(&traces, &SelfMonitorConfig::default());
        let hfr = anomalies
            .iter()
            .find(|a| a.kind == AnomalyKind::HighFailureRate && a.severity == AnomalySeverity::Medium)
            .expect("expected Medium severity HighFailureRate anomaly");
        assert_eq!(
            hfr.suggested_action_structured,
            SuggestedAction::ReduceRiskBudget
        );
    }

    #[test]
    fn d12_recurring_failure_yields_block_step() {
        // 同一步 s9 反复失败 3 次 → BlockStep { step_id: "s9" }
        let mut traces: Vec<_> = (0..3).map(|_| trace_with(ExecutionResult::Partial, Some("s9"))).collect();
        traces.extend((0..7).map(|_| trace_with(ExecutionResult::Success, None)));
        let anomalies = detect_anomalies(&traces, &SelfMonitorConfig::default());
        let rf = anomalies
            .iter()
            .find(|a| a.kind == AnomalyKind::RecurringFailure)
            .expect("expected RecurringFailure anomaly");
        assert_eq!(
            rf.suggested_action_structured,
            SuggestedAction::BlockStep { step_id: "s9".to_string() }
        );
    }
}
