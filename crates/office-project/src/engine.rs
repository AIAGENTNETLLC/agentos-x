//! 项目 / OKR / 绩效纯逻辑引擎（无 DB·输入数据出聚合结果·便于单测）。
//!
//! 把项目进度聚合、OKR 进度自下而上聚合、绩效 KPI 加权评分这些**领域计算**抽成纯函数。
//! EOS 把 `progress` 当 DOUBLE 列由 handler 临时算 / 甚至常存 0.0；本 crate 第一性把聚合规则
//! 显式定义在引擎里，[`store`](crate::store) 调引擎重算后写回缓存列。

use crate::model::{
    Kpi, KpiStatus, Objective, ProjectStatus, WorkItem, WorkItemStatus,
};

/// 引擎错误。
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ProjectEngineError {
    #[error("illegal project status transition: {from} -> {to}")]
    IllegalProjectTransition { from: String, to: String },
    #[error("illegal work item status transition: {from} -> {to}")]
    IllegalWorkItemTransition { from: String, to: String },
}

/// 项目进度聚合：已完成工作项数 / 计入分母的工作项数（cancelled 不计）。
///
/// 返回 0.0~1.0。无可计工作项（全 cancelled 或空）时返回 0.0。
/// 这是 EOS `enterprise_projects.progress` 列的第一性聚合定义（EOS 实际常存 0.0 未算）。
pub fn project_progress(items: &[WorkItem]) -> f64 {
    let counted: Vec<&WorkItem> = items
        .iter()
        .filter(|i| i.status.counts_toward_progress())
        .collect();
    if counted.is_empty() {
        return 0.0;
    }
    let done = counted
        .iter()
        .filter(|i| i.status == WorkItemStatus::Done)
        .count();
    done as f64 / counted.len() as f64
}

/// 校验并产出项目新状态（拦非法流转）。
pub fn transition_project(
    from: ProjectStatus,
    to: ProjectStatus,
) -> Result<ProjectStatus, ProjectEngineError> {
    if from == to || !from.can_transition_to(to) {
        return Err(ProjectEngineError::IllegalProjectTransition {
            from: from.as_str().to_string(),
            to: to.as_str().to_string(),
        });
    }
    Ok(to)
}

/// 校验并产出工作项新状态（拦非法看板跳变）。
pub fn transition_work_item(
    from: WorkItemStatus,
    to: WorkItemStatus,
) -> Result<WorkItemStatus, ProjectEngineError> {
    if from == to || !from.can_transition_to(to) {
        return Err(ProjectEngineError::IllegalWorkItemTransition {
            from: from.as_str().to_string(),
            to: to.as_str().to_string(),
        });
    }
    Ok(to)
}

/// OKR 目标进度聚合：本目标各 KR 的**加权平均进度**（0.0~1.0）。
///
/// 每 KR 进度由 [`crate::model::KeyResult::progress`] 算（按 metric + start/current/target）。
/// 加权：sum(kr.progress * weight) / sum(weight)。无 KR（空目标）→ 0.0；
/// 全 0 权重退化为等权平均（避免除零·防止配置失误整目标进度恒 0）。
pub fn objective_progress(objective: &Objective) -> f64 {
    if objective.key_results.is_empty() {
        return 0.0;
    }
    let total_weight: f64 = objective.key_results.iter().map(|k| k.weight).sum();
    if total_weight <= 0.0 {
        // 等权退化
        let sum: f64 = objective.key_results.iter().map(|k| k.progress()).sum();
        return sum / objective.key_results.len() as f64;
    }
    let weighted: f64 = objective
        .key_results
        .iter()
        .map(|k| k.progress() * k.weight)
        .sum();
    (weighted / total_weight).clamp(0.0, 1.0)
}

/// OKR 对齐树自下而上聚合（rollup）：给定父目标 + 其直接子目标的**已算进度**，
/// 算父目标的对齐进度。
///
/// 第一性规则：父目标对齐进度 = 自身 KR 进度与子目标进度的加权混合。
/// - `self_weight`：父目标自身 KR 的权重占比（0.0~1.0·1.0=完全看自己 / 0.0=完全看子目标）。
/// - 子目标进度等权平均后，按 (1 - self_weight) 混入。
/// - 无子目标时直接返回父自身进度（self_weight 不参与·避免凭空降权）。
///
/// 返回 0.0~1.0。这是 EOS 完全没有的能力（EOS OKR 无父子对齐）。
pub fn objective_rollup(self_progress: f64, child_progresses: &[f64], self_weight: f64) -> f64 {
    let self_p = self_progress.clamp(0.0, 1.0);
    if child_progresses.is_empty() {
        return self_p;
    }
    let w = self_weight.clamp(0.0, 1.0);
    let child_avg: f64 =
        child_progresses.iter().map(|p| p.clamp(0.0, 1.0)).sum::<f64>() / child_progresses.len() as f64;
    (self_p * w + child_avg * (1.0 - w)).clamp(0.0, 1.0)
}

/// 绩效 KPI 加权评分（0.0~1.0 达成率）：把一批 KPI 按权重聚合成综合达成率。
///
/// 只计 active / achieved / missed 状态（cancelled 不计）。每 KPI 达成率由
/// [`crate::model::Kpi::attainment`] 算。加权：sum(att * weight) / sum(weight)。
/// 无可计 KPI → 0.0；全 0 权重 → 等权平均。
///
/// 调用方可把返回的 0~1 达成率乘上自定满分（如 *5.0）作为 `overall_score` 建议分。
pub fn kpi_weighted_attainment(kpis: &[Kpi]) -> f64 {
    let counted: Vec<&Kpi> = kpis
        .iter()
        .filter(|k| k.status != KpiStatus::Cancelled)
        .collect();
    if counted.is_empty() {
        return 0.0;
    }
    let total_weight: f64 = counted.iter().map(|k| k.weight).sum();
    if total_weight <= 0.0 {
        let sum: f64 = counted.iter().map(|k| k.attainment()).sum();
        return sum / counted.len() as f64;
    }
    let weighted: f64 = counted.iter().map(|k| k.attainment() * k.weight).sum();
    (weighted / total_weight).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        KeyResult, KeyResultMetric, OkrPeriod, PerfPeriod, PrincipalRef, WorkItemPriority,
        WorkItemType,
    };
    use chrono::Utc;

    fn work_item(status: WorkItemStatus) -> WorkItem {
        let now = Utc::now();
        WorkItem {
            work_item_id: format!("wi-{}", uuid::Uuid::new_v4()),
            organization_id: "org".into(),
            project_id: "p1".into(),
            item_type: WorkItemType::Task,
            title: "t".into(),
            description: None,
            status,
            priority: WorkItemPriority::Medium,
            assignee: None,
            parent_id: None,
            due_date: None,
            tags: vec![],
            created_by: PrincipalRef::person("u"),
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn project_progress_done_over_counted() {
        let items = vec![
            work_item(WorkItemStatus::Done),
            work_item(WorkItemStatus::Done),
            work_item(WorkItemStatus::InProgress),
            work_item(WorkItemStatus::Cancelled), // 不计分母
        ];
        // 2 done / 3 counted (cancelled 排除)
        assert!((project_progress(&items) - 2.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn project_progress_empty_or_all_cancelled_is_zero() {
        assert_eq!(project_progress(&[]), 0.0);
        let all_cancel = vec![
            work_item(WorkItemStatus::Cancelled),
            work_item(WorkItemStatus::Cancelled),
        ];
        assert_eq!(project_progress(&all_cancel), 0.0);
    }

    #[test]
    fn transition_project_legal_illegal() {
        assert_eq!(
            transition_project(ProjectStatus::Planning, ProjectStatus::Active).unwrap(),
            ProjectStatus::Active
        );
        let err = transition_project(ProjectStatus::Planning, ProjectStatus::Completed).unwrap_err();
        assert!(matches!(
            err,
            ProjectEngineError::IllegalProjectTransition { .. }
        ));
        // 自转拦
        assert!(transition_project(ProjectStatus::Active, ProjectStatus::Active).is_err());
    }

    #[test]
    fn transition_work_item_legal_illegal() {
        assert_eq!(
            transition_work_item(WorkItemStatus::Backlog, WorkItemStatus::Todo).unwrap(),
            WorkItemStatus::Todo
        );
        assert!(
            transition_work_item(WorkItemStatus::Backlog, WorkItemStatus::Done).is_err()
        );
    }

    fn objective(krs: Vec<KeyResult>) -> Objective {
        let now = Utc::now();
        Objective {
            objective_id: "o1".into(),
            organization_id: "org".into(),
            title: "增长".into(),
            owner: PrincipalRef::person("ceo"),
            project_id: None,
            parent_objective_id: None,
            period: OkrPeriod::quarter(2026, 2).unwrap(),
            key_results: krs,
            progress: 0.0,
            created_at: now,
            updated_at: now,
        }
    }

    fn kr(progress_target: (f64, f64, f64), weight: f64) -> KeyResult {
        let (start, current, target) = progress_target;
        KeyResult {
            kr_id: format!("kr-{}", uuid::Uuid::new_v4()),
            title: "kr".into(),
            metric: KeyResultMetric::Numeric,
            start_value: start,
            current_value: current,
            target_value: target,
            weight,
        }
    }

    #[test]
    fn objective_progress_weighted() {
        // KR1 进度 1.0 权重 3 ; KR2 进度 0.0 权重 1 → (1*3+0*1)/4 = 0.75
        let o = objective(vec![
            kr((0.0, 100.0, 100.0), 3.0),
            kr((0.0, 0.0, 100.0), 1.0),
        ]);
        assert!((objective_progress(&o) - 0.75).abs() < 1e-9);
    }

    #[test]
    fn objective_progress_empty_and_zero_weight() {
        assert_eq!(objective_progress(&objective(vec![])), 0.0);
        // 全 0 权重 → 等权平均：进度 1.0 与 0.5 → 0.75
        let o = objective(vec![
            kr((0.0, 100.0, 100.0), 0.0),
            kr((0.0, 50.0, 100.0), 0.0),
        ]);
        assert!((objective_progress(&o) - 0.75).abs() < 1e-9);
    }

    #[test]
    fn objective_rollup_mixes_self_and_children() {
        // 自身 0.8 权 0.5 ; 子目标 [0.4, 0.6] 平均 0.5 → 0.8*0.5 + 0.5*0.5 = 0.65
        let r = objective_rollup(0.8, &[0.4, 0.6], 0.5);
        assert!((r - 0.65).abs() < 1e-9);
        // 无子目标 → 直接自身进度
        assert_eq!(objective_rollup(0.42, &[], 0.5), 0.42);
        // 完全看子目标（self_weight=0）
        let only_child = objective_rollup(1.0, &[0.2, 0.4], 0.0);
        assert!((only_child - 0.3).abs() < 1e-9);
    }

    fn kpi(target: f64, current: f64, weight: f64, status: KpiStatus) -> Kpi {
        let now = Utc::now();
        Kpi {
            kpi_id: format!("k-{}", uuid::Uuid::new_v4()),
            organization_id: "org".into(),
            period: PerfPeriod::new("2026-H1"),
            employee: PrincipalRef::person("e"),
            manager: PrincipalRef::person("m"),
            title: "kpi".into(),
            metric_key: "x".into(),
            target_value: target,
            current_value: current,
            unit: None,
            weight,
            status,
            source_objective_id: None,
            created_by: PrincipalRef::person("m"),
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn kpi_weighted_attainment_excludes_cancelled() {
        // KPI1 att 1.0 (100/100) 权 2 ; KPI2 att 0.5 (50/100) 权 2 ; cancelled 不计
        let kpis = vec![
            kpi(100.0, 100.0, 2.0, KpiStatus::Achieved),
            kpi(100.0, 50.0, 2.0, KpiStatus::Active),
            kpi(100.0, 0.0, 5.0, KpiStatus::Cancelled),
        ];
        // (1*2 + 0.5*2)/4 = 0.75
        assert!((kpi_weighted_attainment(&kpis) - 0.75).abs() < 1e-9);
    }

    #[test]
    fn kpi_weighted_attainment_empty_is_zero() {
        assert_eq!(kpi_weighted_attainment(&[]), 0.0);
        assert_eq!(
            kpi_weighted_attainment(&[kpi(100.0, 50.0, 1.0, KpiStatus::Cancelled)]),
            0.0
        );
    }
}
