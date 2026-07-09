//! T-PLAN-1：动态重规划（Wave 7 · 协作闭环）。
//!
//! 让 [`RuleBasedMultiStepPlanner`] 能在执行中根据人类纠偏调整计划。
//!
//! ## 设计
//! - 不修改 `planner.rs` 的核心 `plan()` 逻辑（保持稳定）
//! - 提供独立的 `PlanEditor` 操作已生成的 plan
//! - 支持 5 种编辑操作：replan / adjust_step / insert_step / remove_step / replace_step
//! - `PlanStatus` 状态机扩展：Draft/Running/Paused/Replanning/Adjusted/Completed/Cancelled/Failed
//! - 与 T-RUN-1 联动：cancel 后可 replan + resume
//!
//! ## 安全
//! - 编辑操作记录 `PlanEditHistory`·可审计
//! - 步骤 ID 唯一性校验（insert 时不能与已有 ID 冲突）
//! - 状态转换校验（终态不可变更）

use kernel_contracts::{CapabilityPlanStep, NaturalLanguageCapabilityPlan};
use serde::{Deserialize, Serialize};
use serde_json::Value;

// ─── 错误 ────────────────────────────────────────────────────────────────────

/// 重规划错误。
#[derive(Debug, thiserror::Error)]
pub enum PlanEditError {
    #[error("step `{0}` not found")]
    StepNotFound(String),
    #[error("step id `{0}` already exists")]
    StepIdConflict(String),
    #[error("invalid step id `{0}` (non-empty, no special chars)")]
    InvalidStepId(String),
    #[error("plan is in terminal state `{0}`")]
    TerminalState(String),
    #[error("invalid state transition: {0} -> {1}")]
    InvalidTransition(String, String),
    #[error("empty plan cannot be edited")]
    EmptyPlan,
}

// ─── PlanStatus 状态机 ───────────────────────────────────────────────────────

/// 计划状态机（扩展版）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Draft,
    Running,
    Paused,
    Replanning,
    Adjusted,
    Completed,
    Cancelled,
    Failed,
}

impl PlanStatus {
    pub fn is_terminal(&self) -> bool {
        matches!(self, PlanStatus::Completed | PlanStatus::Cancelled | PlanStatus::Failed)
    }

    pub fn is_active(&self) -> bool {
        matches!(self, PlanStatus::Running | PlanStatus::Paused | PlanStatus::Replanning | PlanStatus::Adjusted)
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            PlanStatus::Draft => "draft",
            PlanStatus::Running => "running",
            PlanStatus::Paused => "paused",
            PlanStatus::Replanning => "replanning",
            PlanStatus::Adjusted => "adjusted",
            PlanStatus::Completed => "completed",
            PlanStatus::Cancelled => "cancelled",
            PlanStatus::Failed => "failed",
        }
    }

    /// 校验状态转换是否合法。
    pub fn can_transition_to(&self, target: &PlanStatus) -> bool {
        if self.is_terminal() {
            return false;
        }
        match self {
            PlanStatus::Draft => matches!(
                target,
                PlanStatus::Running | PlanStatus::Cancelled | PlanStatus::Failed
            ),
            PlanStatus::Running => matches!(
                target,
                PlanStatus::Paused
                    | PlanStatus::Replanning
                    | PlanStatus::Adjusted
                    | PlanStatus::Completed
                    | PlanStatus::Cancelled
                    | PlanStatus::Failed
            ),
            PlanStatus::Paused => matches!(
                target,
                PlanStatus::Running | PlanStatus::Replanning | PlanStatus::Cancelled | PlanStatus::Failed
            ),
            PlanStatus::Replanning => matches!(
                target,
                PlanStatus::Running | PlanStatus::Adjusted | PlanStatus::Cancelled | PlanStatus::Failed
            ),
            PlanStatus::Adjusted => matches!(
                target,
                PlanStatus::Running | PlanStatus::Paused | PlanStatus::Completed | PlanStatus::Cancelled | PlanStatus::Failed
            ),
            _ => false,
        }
    }
}

// ─── 编辑历史 ────────────────────────────────────────────────────────────────

/// 计划编辑操作类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanEditOp {
    Replan,
    AdjustStep,
    InsertStep,
    RemoveStep,
    ReplaceStep,
}

/// 编辑历史条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanEditHistory {
    pub op: PlanEditOp,
    pub step_id: Option<String>,
    pub timestamp: u64,
    pub reason: String,
}

// ─── 校验 ────────────────────────────────────────────────────────────────────

/// 校验步骤 ID：非空，只允许字母数字/下划线/连字符。
pub fn validate_step_id(id: &str) -> Result<(), PlanEditError> {
    if id.is_empty() {
        return Err(PlanEditError::InvalidStepId(id.to_string()));
    }
    let valid = id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !valid {
        return Err(PlanEditError::InvalidStepId(id.to_string()));
    }
    Ok(())
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// ══════════════════════════════════════════════════════════════════════════════
// PlanEditor
// ══════════════════════════════════════════════════════════════════════════════

/// 可编辑的计划：包装 NaturalLanguageCapabilityPlan + 状态 + 编辑历史。
#[derive(Debug, Clone)]
pub struct EditablePlan {
    pub run_id: String,
    pub planner: String,
    pub steps: Vec<CapabilityPlanStep>,
    pub receipt_refs: Vec<String>,
    pub status: PlanStatus,
    pub edit_history: Vec<PlanEditHistory>,
}

impl EditablePlan {
    /// 从 NaturalLanguageCapabilityPlan 创建。
    pub fn from_plan(plan: NaturalLanguageCapabilityPlan) -> Self {
        Self {
            run_id: plan.run_id,
            planner: plan.planner,
            steps: plan.steps,
            receipt_refs: plan.receipt_refs,
            status: PlanStatus::Draft,
            edit_history: Vec::new(),
        }
    }

    /// 转回 NaturalLanguageCapabilityPlan（丢弃状态和历史）。
    pub fn to_plan(&self) -> NaturalLanguageCapabilityPlan {
        NaturalLanguageCapabilityPlan {
            run_id: self.run_id.clone(),
            planner: self.planner.clone(),
            steps: self.steps.clone(),
            receipt_refs: self.receipt_refs.clone(),
        }
    }

    /// 转换状态（校验合法性）。
    pub fn transition_to(&mut self, target: PlanStatus) -> Result<(), PlanEditError> {
        if self.status.is_terminal() {
            return Err(PlanEditError::TerminalState(self.status.as_str().to_string()));
        }
        if !self.status.can_transition_to(&target) {
            return Err(PlanEditError::InvalidTransition(
                self.status.as_str().to_string(),
                target.as_str().to_string(),
            ));
        }
        self.status = target;
        Ok(())
    }

    /// 查找步骤索引。
    fn find_step_index(&self, step_id: &str) -> Option<usize> {
        self.steps.iter().position(|s| s.step_id == step_id)
    }

    /// 检查步骤 ID 是否已存在。
    fn has_step_id(&self, step_id: &str) -> bool {
        self.steps.iter().any(|s| s.step_id == step_id)
    }

    // ─── 编辑操作 ─────────────────────────────────────────────────────────────

    /// 调整步骤参数（merge 新参数到现有 params）。
    pub fn adjust_step(
        &mut self,
        step_id: &str,
        new_params: Value,
    ) -> Result<(), PlanEditError> {
        tracing::info!(plan_id = %self.run_id, step_id = %step_id, "adjust_step: adjusting step");
        if self.status.is_terminal() {
            let e = PlanEditError::TerminalState(self.status.as_str().to_string());
            tracing::warn!(plan_id = %self.run_id, step_id = %step_id, error = %e, "adjust_step: adjust failed");
            return Err(e);
        }
        let idx = self
            .find_step_index(step_id)
            .ok_or_else(|| PlanEditError::StepNotFound(step_id.to_string()))
            .map_err(|e| {
                tracing::warn!(plan_id = %self.run_id, step_id = %step_id, error = %e, "adjust_step: adjust failed");
                e
            })?;

        // merge params
        if let (Some(existing), Some(new_obj)) =
            (self.steps[idx].params.as_object(), new_params.as_object())
        {
            let mut merged = existing.clone();
            for (k, v) in new_obj {
                merged.insert(k.clone(), v.clone());
            }
            self.steps[idx].params = Value::Object(merged);
        } else {
            // 如果现有 params 不是 object 或 new 不是 object，直接替换
            self.steps[idx].params = new_params;
        }

        self.edit_history.push(PlanEditHistory {
            op: PlanEditOp::AdjustStep,
            step_id: Some(step_id.to_string()),
            timestamp: unix_now(),
            reason: "params adjusted".to_string(),
        });

        if self.status == PlanStatus::Running {
            self.status = PlanStatus::Adjusted;
        }
        tracing::info!(plan_id = %self.run_id, step_id = %step_id, "adjust_step: step adjusted");
        Ok(())
    }

    /// 在指定步骤之后插入新步骤。
    pub fn insert_step(
        &mut self,
        after_step_id: &str,
        new_step: CapabilityPlanStep,
    ) -> Result<(), PlanEditError> {
        tracing::info!(plan_id = %self.run_id, step_id = %after_step_id, "insert_step: inserting step");
        if self.status.is_terminal() {
            let e = PlanEditError::TerminalState(self.status.as_str().to_string());
            tracing::warn!(plan_id = %self.run_id, step_id = %after_step_id, error = %e, "insert_step: insert failed");
            return Err(e);
        }
        validate_step_id(&new_step.step_id).map_err(|e| {
            tracing::warn!(plan_id = %self.run_id, step_id = %after_step_id, error = %e, "insert_step: insert failed");
            e
        })?;
        if self.has_step_id(&new_step.step_id) {
            let e = PlanEditError::StepIdConflict(new_step.step_id.clone());
            tracing::warn!(plan_id = %self.run_id, step_id = %after_step_id, error = %e, "insert_step: insert failed");
            return Err(e);
        }
        let idx = self
            .find_step_index(after_step_id)
            .ok_or_else(|| PlanEditError::StepNotFound(after_step_id.to_string()))
            .map_err(|e| {
                tracing::warn!(plan_id = %self.run_id, step_id = %after_step_id, error = %e, "insert_step: insert failed");
                e
            })?;

        self.steps.insert(idx + 1, new_step);

        self.edit_history.push(PlanEditHistory {
            op: PlanEditOp::InsertStep,
            step_id: Some(after_step_id.to_string()),
            timestamp: unix_now(),
            reason: format!("inserted step after {after_step_id}"),
        });

        if self.status == PlanStatus::Running {
            self.status = PlanStatus::Adjusted;
        }
        tracing::info!(plan_id = %self.run_id, step_id = %after_step_id, "insert_step: step inserted");
        Ok(())
    }

    /// 在计划末尾追加步骤。
    pub fn append_step(&mut self, new_step: CapabilityPlanStep) -> Result<(), PlanEditError> {
        if self.status.is_terminal() {
            return Err(PlanEditError::TerminalState(self.status.as_str().to_string()));
        }
        validate_step_id(&new_step.step_id)?;
        if self.has_step_id(&new_step.step_id) {
            return Err(PlanEditError::StepIdConflict(new_step.step_id.clone()));
        }
        self.steps.push(new_step);

        self.edit_history.push(PlanEditHistory {
            op: PlanEditOp::InsertStep,
            step_id: None,
            timestamp: unix_now(),
            reason: "appended step".to_string(),
        });

        if self.status == PlanStatus::Running {
            self.status = PlanStatus::Adjusted;
        }
        Ok(())
    }

    /// 移除步骤。
    pub fn remove_step(&mut self, step_id: &str) -> Result<CapabilityPlanStep, PlanEditError> {
        tracing::info!(plan_id = %self.run_id, step_id = %step_id, "remove_step: removing step");
        if self.status.is_terminal() {
            let e = PlanEditError::TerminalState(self.status.as_str().to_string());
            tracing::warn!(plan_id = %self.run_id, step_id = %step_id, error = %e, "remove_step: remove failed");
            return Err(e);
        }
        if self.steps.len() == 1 {
            let e = PlanEditError::EmptyPlan;
            tracing::warn!(plan_id = %self.run_id, step_id = %step_id, error = %e, "remove_step: remove failed");
            return Err(e);
        }
        let idx = self
            .find_step_index(step_id)
            .ok_or_else(|| PlanEditError::StepNotFound(step_id.to_string()))
            .map_err(|e| {
                tracing::warn!(plan_id = %self.run_id, step_id = %step_id, error = %e, "remove_step: remove failed");
                e
            })?;

        let removed = self.steps.remove(idx);

        self.edit_history.push(PlanEditHistory {
            op: PlanEditOp::RemoveStep,
            step_id: Some(step_id.to_string()),
            timestamp: unix_now(),
            reason: format!("removed step {step_id}"),
        });

        if self.status == PlanStatus::Running {
            self.status = PlanStatus::Adjusted;
        }
        tracing::info!(plan_id = %self.run_id, step_id = %step_id, "remove_step: step removed");
        Ok(removed)
    }

    /// 替换步骤（保留 step_id·替换其他字段）。
    pub fn replace_step(
        &mut self,
        step_id: &str,
        new_step: CapabilityPlanStep,
    ) -> Result<(), PlanEditError> {
        tracing::info!(plan_id = %self.run_id, step_id = %step_id, "replace_step: replacing step");
        if self.status.is_terminal() {
            let e = PlanEditError::TerminalState(self.status.as_str().to_string());
            tracing::warn!(plan_id = %self.run_id, step_id = %step_id, error = %e, "replace_step: replace failed");
            return Err(e);
        }
        let idx = self
            .find_step_index(step_id)
            .ok_or_else(|| PlanEditError::StepNotFound(step_id.to_string()))
            .map_err(|e| {
                tracing::warn!(plan_id = %self.run_id, step_id = %step_id, error = %e, "replace_step: replace failed");
                e
            })?;

        // 替换时保持原 step_id（或允许改·但新 ID 不能冲突）
        if new_step.step_id != step_id {
            validate_step_id(&new_step.step_id).map_err(|e| {
                tracing::warn!(plan_id = %self.run_id, step_id = %step_id, error = %e, "replace_step: replace failed");
                e
            })?;
            if self.has_step_id(&new_step.step_id) {
                let e = PlanEditError::StepIdConflict(new_step.step_id.clone());
                tracing::warn!(plan_id = %self.run_id, step_id = %step_id, error = %e, "replace_step: replace failed");
                return Err(e);
            }
        }

        self.steps[idx] = new_step;

        self.edit_history.push(PlanEditHistory {
            op: PlanEditOp::ReplaceStep,
            step_id: Some(step_id.to_string()),
            timestamp: unix_now(),
            reason: format!("replaced step {step_id}"),
        });

        if self.status == PlanStatus::Running {
            self.status = PlanStatus::Adjusted;
        }
        tracing::info!(plan_id = %self.run_id, step_id = %step_id, "replace_step: step replaced");
        Ok(())
    }

    /// 重规划：基于人类反馈重新生成步骤列表。
    ///
    /// 调用方提供新的步骤列表·完全替换现有步骤。
    /// 旧步骤被记录在历史中。
    pub fn replan(&mut self, new_steps: Vec<CapabilityPlanStep>, reason: &str) -> Result<(), PlanEditError> {
        tracing::info!(plan_id = %self.run_id, new_steps = new_steps.len(), reason = %reason, "replan: replanning");
        if self.status.is_terminal() {
            let e = PlanEditError::TerminalState(self.status.as_str().to_string());
            tracing::warn!(plan_id = %self.run_id, reason = %reason, error = %e, "replan: replan failed");
            return Err(e);
        }
        // 校验新步骤 ID 唯一性
        let mut seen_ids = std::collections::HashSet::new();
        for step in &new_steps {
            validate_step_id(&step.step_id).map_err(|e| {
                tracing::warn!(plan_id = %self.run_id, reason = %reason, error = %e, "replan: replan failed");
                e
            })?;
            if !seen_ids.insert(step.step_id.clone()) {
                let e = PlanEditError::StepIdConflict(step.step_id.clone());
                tracing::warn!(plan_id = %self.run_id, reason = %reason, error = %e, "replan: replan failed");
                return Err(e);
            }
        }

        let old_count = self.steps.len();
        self.steps = new_steps;

        self.edit_history.push(PlanEditHistory {
            op: PlanEditOp::Replan,
            step_id: None,
            timestamp: unix_now(),
            reason: format!("{reason} (replaced {old_count} steps)"),
        });

        self.status = PlanStatus::Replanning;
        tracing::info!(plan_id = %self.run_id, "replan: replanned");
        Ok(())
    }

    /// 获取编辑历史。
    pub fn edit_count(&self) -> usize {
        self.edit_history.len()
    }

    /// 获取步骤数。
    pub fn step_count(&self) -> usize {
        self.steps.len()
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_step(id: &str, cap: &str) -> CapabilityPlanStep {
        CapabilityPlanStep {
            step_id: id.to_string(),
            capability_id: cap.to_string(),
            action_class: "read_only".to_string(),
            safety_declaration: json!({}),
            params: json!({}),
            requires_approval: false,
            policy_reason: "test".to_string(),
        }
    }

    fn make_plan(steps: Vec<CapabilityPlanStep>) -> EditablePlan {
        EditablePlan::from_plan(NaturalLanguageCapabilityPlan {
            run_id: "run-test".to_string(),
            planner: "rule_based".to_string(),
            steps,
            receipt_refs: vec![],
        })
    }

    // ─── PlanStatus ───────────────────────────────────────────────────────────

    #[test]
    fn terminal_states_cannot_transition() {
        for status in &[PlanStatus::Completed, PlanStatus::Cancelled, PlanStatus::Failed] {
            assert!(status.is_terminal());
            assert!(!status.can_transition_to(&PlanStatus::Running));
            assert!(!status.can_transition_to(&PlanStatus::Draft));
        }
    }

    #[test]
    fn draft_can_start_running() {
        assert!(PlanStatus::Draft.can_transition_to(&PlanStatus::Running));
        assert!(PlanStatus::Draft.can_transition_to(&PlanStatus::Cancelled));
    }

    #[test]
    fn running_can_pause_and_replan() {
        assert!(PlanStatus::Running.can_transition_to(&PlanStatus::Paused));
        assert!(PlanStatus::Running.can_transition_to(&PlanStatus::Replanning));
        assert!(PlanStatus::Running.can_transition_to(&PlanStatus::Adjusted));
        assert!(PlanStatus::Running.can_transition_to(&PlanStatus::Completed));
    }

    #[test]
    fn paused_can_resume() {
        assert!(PlanStatus::Paused.can_transition_to(&PlanStatus::Running));
        assert!(PlanStatus::Paused.can_transition_to(&PlanStatus::Replanning));
    }

    #[test]
    fn replanning_can_resume_or_adjust() {
        assert!(PlanStatus::Replanning.can_transition_to(&PlanStatus::Running));
        assert!(PlanStatus::Replanning.can_transition_to(&PlanStatus::Adjusted));
    }

    #[test]
    fn cannot_transition_to_draft() {
        // 任何状态都不能回到 Draft
        assert!(!PlanStatus::Running.can_transition_to(&PlanStatus::Draft));
        assert!(!PlanStatus::Paused.can_transition_to(&PlanStatus::Draft));
    }

    #[test]
    fn is_active_returns_true_for_non_terminal() {
        assert!(PlanStatus::Running.is_active());
        assert!(PlanStatus::Paused.is_active());
        assert!(PlanStatus::Replanning.is_active());
        assert!(PlanStatus::Adjusted.is_active());
        assert!(!PlanStatus::Draft.is_active());
        assert!(!PlanStatus::Completed.is_active());
    }

    // ─── 校验 ─────────────────────────────────────────────────────────────────

    #[test]
    fn validate_step_id_accepts_valid() {
        assert!(validate_step_id("step_1").is_ok());
        assert!(validate_step_id("step-1-read-file").is_ok());
        assert!(validate_step_id("STEP1").is_ok());
    }

    #[test]
    fn validate_step_id_rejects_empty() {
        assert!(validate_step_id("").is_err());
    }

    #[test]
    fn validate_step_id_rejects_special_chars() {
        assert!(validate_step_id("step 1").is_err());
        assert!(validate_step_id("step.1").is_err());
        assert!(validate_step_id("step/1").is_err());
        assert!(validate_step_id("step@1").is_err());
    }

    // ─── EditablePlan 基础 ────────────────────────────────────────────────────

    #[test]
    fn from_plan_creates_draft() {
        let plan = make_plan(vec![make_step("s1", "cap"), make_step("s2", "cap")]);
        assert_eq!(plan.status, PlanStatus::Draft);
        assert_eq!(plan.step_count(), 2);
        assert_eq!(plan.edit_count(), 0);
    }

    #[test]
    fn to_plan_roundtrip() {
        let steps = vec![make_step("s1", "cap")];
        let editable = make_plan(steps.clone());
        let recovered = editable.to_plan();
        assert_eq!(recovered.steps.len(), 1);
        assert_eq!(recovered.steps[0].step_id, "s1");
    }

    #[test]
    fn transition_to_running_works() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        plan.transition_to(PlanStatus::Running).unwrap();
        assert_eq!(plan.status, PlanStatus::Running);
    }

    #[test]
    fn transition_from_terminal_fails() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        plan.transition_to(PlanStatus::Running).unwrap();
        plan.transition_to(PlanStatus::Completed).unwrap();
        assert!(plan.transition_to(PlanStatus::Running).is_err());
    }

    #[test]
    fn invalid_transition_fails() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        // Draft -> Paused is invalid
        assert!(plan.transition_to(PlanStatus::Paused).is_err());
    }

    // ─── adjust_step ──────────────────────────────────────────────────────────

    #[test]
    fn adjust_step_merges_params() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        plan.steps[0].params = json!({"a": 1, "b": 2});

        plan.adjust_step("s1", json!({"b": 99, "c": 3})).unwrap();

        assert_eq!(plan.steps[0].params["a"], 1);      // 保留
        assert_eq!(plan.steps[0].params["b"], 99);     // 更新
        assert_eq!(plan.steps[0].params["c"], 3);      // 新增
        assert_eq!(plan.edit_count(), 1);
    }

    #[test]
    fn adjust_step_not_found_fails() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        assert!(plan.adjust_step("nonexistent", json!({})).is_err());
    }

    #[test]
    fn adjust_step_in_terminal_fails() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        plan.transition_to(PlanStatus::Running).unwrap();
        plan.transition_to(PlanStatus::Completed).unwrap();
        assert!(plan.adjust_step("s1", json!({})).is_err());
    }

    #[test]
    fn adjust_step_marks_adjusted_when_running() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        plan.transition_to(PlanStatus::Running).unwrap();
        plan.adjust_step("s1", json!({"x": 1})).unwrap();
        assert_eq!(plan.status, PlanStatus::Adjusted);
    }

    // ─── insert_step ──────────────────────────────────────────────────────────

    #[test]
    fn insert_step_after_existing() {
        let mut plan = make_plan(vec![make_step("s1", "cap"), make_step("s3", "cap")]);
        plan.insert_step("s1", make_step("s2", "cap")).unwrap();
        assert_eq!(plan.step_count(), 3);
        assert_eq!(plan.steps[0].step_id, "s1");
        assert_eq!(plan.steps[1].step_id, "s2");
        assert_eq!(plan.steps[2].step_id, "s3");
    }

    #[test]
    fn insert_step_at_end() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        plan.insert_step("s1", make_step("s2", "cap")).unwrap();
        assert_eq!(plan.steps[1].step_id, "s2");
    }

    #[test]
    fn insert_step_id_conflict_fails() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        assert!(plan.insert_step("s1", make_step("s1", "cap")).is_err());
    }

    #[test]
    fn insert_step_after_nonexistent_fails() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        assert!(plan.insert_step("nope", make_step("s2", "cap")).is_err());
    }

    #[test]
    fn insert_step_invalid_id_fails() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        let mut bad_step = make_step("s1", "cap");
        bad_step.step_id = "bad id".to_string();
        assert!(plan.insert_step("s1", bad_step).is_err());
    }

    // ─── append_step ──────────────────────────────────────────────────────────

    #[test]
    fn append_step_adds_to_end() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        plan.append_step(make_step("s2", "cap")).unwrap();
        assert_eq!(plan.step_count(), 2);
        assert_eq!(plan.steps[1].step_id, "s2");
    }

    #[test]
    fn append_step_conflict_fails() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        assert!(plan.append_step(make_step("s1", "cap")).is_err());
    }

    // ─── remove_step ──────────────────────────────────────────────────────────

    #[test]
    fn remove_step_returns_removed() {
        let mut plan = make_plan(vec![make_step("s1", "cap"), make_step("s2", "cap")]);
        let removed = plan.remove_step("s1").unwrap();
        assert_eq!(removed.step_id, "s1");
        assert_eq!(plan.step_count(), 1);
        assert_eq!(plan.steps[0].step_id, "s2");
    }

    #[test]
    fn remove_last_step_fails() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        assert!(plan.remove_step("s1").is_err());
    }

    #[test]
    fn remove_step_not_found_fails() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        assert!(plan.remove_step("nope").is_err());
    }

    // ─── replace_step ─────────────────────────────────────────────────────────

    #[test]
    fn replace_step_same_id() {
        let mut plan = make_plan(vec![make_step("s1", "cap_a")]);
        let new_step = make_step("s1", "cap_b");
        plan.replace_step("s1", new_step).unwrap();
        assert_eq!(plan.steps[0].capability_id, "cap_b");
    }

    #[test]
    fn replace_step_change_id() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        let new_step = make_step("s1_new", "cap");
        plan.replace_step("s1", new_step).unwrap();
        assert_eq!(plan.steps[0].step_id, "s1_new");
    }

    #[test]
    fn replace_step_id_conflict_with_other() {
        let mut plan = make_plan(vec![make_step("s1", "cap"), make_step("s2", "cap")]);
        let new_step = make_step("s2", "cap"); // 改 s1 为 s2 但 s2 已存在
        assert!(plan.replace_step("s1", new_step).is_err());
    }

    #[test]
    fn replace_step_not_found_fails() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        assert!(plan.replace_step("nope", make_step("s1", "cap")).is_err());
    }

    // ─── replan ───────────────────────────────────────────────────────────────

    #[test]
    fn replan_replaces_all_steps() {
        let mut plan = make_plan(vec![make_step("s1", "cap"), make_step("s2", "cap")]);
        plan.transition_to(PlanStatus::Running).unwrap();
        let new_steps = vec![
            make_step("new_1", "cap"),
            make_step("new_2", "cap"),
            make_step("new_3", "cap"),
        ];
        plan.replan(new_steps, "user requested different approach").unwrap();
        assert_eq!(plan.step_count(), 3);
        assert_eq!(plan.steps[0].step_id, "new_1");
        assert_eq!(plan.status, PlanStatus::Replanning);
        assert_eq!(plan.edit_count(), 1);
    }

    #[test]
    fn replan_with_duplicate_ids_fails() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        let new_steps = vec![
            make_step("dup", "cap"),
            make_step("dup", "cap"),
        ];
        assert!(plan.replan(new_steps, "test").is_err());
    }

    #[test]
    fn replan_in_terminal_fails() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        plan.transition_to(PlanStatus::Running).unwrap();
        plan.transition_to(PlanStatus::Completed).unwrap();
        assert!(plan.replan(vec![make_step("s2", "cap")], "test").is_err());
    }

    #[test]
    fn replan_with_empty_steps_allowed() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        plan.replan(vec![], "cleared").unwrap();
        assert_eq!(plan.step_count(), 0);
    }

    // ─── 编辑历史 ─────────────────────────────────────────────────────────────

    #[test]
    fn edit_history_records_all_ops() {
        let mut plan = make_plan(vec![make_step("s1", "cap"), make_step("s2", "cap")]);
        plan.adjust_step("s1", json!({"x": 1})).unwrap();
        plan.insert_step("s1", make_step("s1b", "cap")).unwrap();
        plan.remove_step("s2").unwrap();
        plan.replace_step("s1b", make_step("s1b", "cap_new")).unwrap();

        assert_eq!(plan.edit_count(), 4);
        assert_eq!(plan.edit_history[0].op, PlanEditOp::AdjustStep);
        assert_eq!(plan.edit_history[1].op, PlanEditOp::InsertStep);
        assert_eq!(plan.edit_history[2].op, PlanEditOp::RemoveStep);
        assert_eq!(plan.edit_history[3].op, PlanEditOp::ReplaceStep);
    }

    #[test]
    fn edit_history_has_timestamps() {
        let mut plan = make_plan(vec![make_step("s1", "cap")]);
        plan.adjust_step("s1", json!({})).unwrap();
        assert!(plan.edit_history[0].timestamp > 0);
    }

    // ─── 端到端 ───────────────────────────────────────────────────────────────

    #[test]
    fn end_to_end_plan_lifecycle() {
        // 创建 → 运行 → 暂停 → 重规划 → 恢复 → 完成
        let mut plan = make_plan(vec![make_step("s1", "cap"), make_step("s2", "cap")]);

        plan.transition_to(PlanStatus::Running).unwrap();
        plan.adjust_step("s1", json!({"param": "value"})).unwrap();
        assert_eq!(plan.status, PlanStatus::Adjusted);

        plan.transition_to(PlanStatus::Paused).unwrap();
        plan.transition_to(PlanStatus::Replanning).unwrap();
        plan.replan(vec![make_step("new1", "cap"), make_step("new2", "cap")], "user feedback").unwrap();

        plan.transition_to(PlanStatus::Running).unwrap();
        plan.transition_to(PlanStatus::Completed).unwrap();

        assert!(plan.status.is_terminal());
        assert!(plan.edit_count() >= 2);
    }

    #[test]
    fn plan_status_serializes_correctly() {
        let json = serde_json::to_string(&PlanStatus::Replanning).unwrap();
        assert_eq!(json, "\"replanning\"");
        let json = serde_json::to_string(&PlanStatus::Adjusted).unwrap();
        assert_eq!(json, "\"adjusted\"");
    }

    #[test]
    fn edit_op_serializes_to_snake_case() {
        let json = serde_json::to_string(&PlanEditOp::AdjustStep).unwrap();
        assert_eq!(json, "\"adjust_step\"");
        let json = serde_json::to_string(&PlanEditOp::InsertStep).unwrap();
        assert_eq!(json, "\"insert_step\"");
    }
}
