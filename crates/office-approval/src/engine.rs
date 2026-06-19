//! 审批引擎纯逻辑（无 DB·输入旧态出新态·便于单测状态机）。
//!
//! 重塑自 EOS `app.rs` 的 `process_approval` / `transfer_approval` / `add_approval_sign` /
//! `withdraw_approval` 中的**领域状态推进**部分——把散在 axum handler 里、夹杂 org 校验 /
//! todo / 实时事件 / idempotency 的状态机逻辑**抽成纯函数**，删多租户外壳。
//!
//! 设计：引擎不持有 DB，只做"给定当前实例 + 步骤 + 一个动作 → 算出应有的新状态"。
//! [`store`](crate::store) 拿引擎算出的结果落库（事务 + 状态事件留痕）。
//!
//! # 会签 / 或签推进判定
//! 同一 `step_index` 下可有多审批人行（会签 / 或签）。某审批人决策后，引擎按本步 SignMode
//! 聚合同步兄弟行判定本步是否"已决"：
//! - 顺签 Sequential / 会签 All：任一拒绝 → 整单拒绝；全部通过 → 本步通过推进。
//! - 或签 Any：任一通过 → 本步通过推进（其余兄弟行转 cancelled）；全部拒绝 → 整单拒绝。

use chrono::Utc;
use thiserror::Error;
use uuid::Uuid;

use crate::model::{
    ApprovalInstance, ApprovalStatus, ApprovalStep, ApprovalStepStatus, ApprovalTemplate,
    PrincipalRef, SignMode,
};

/// 引擎错误。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ApprovalEngineError {
    #[error("template has no steps")]
    EmptyTemplate,
    #[error("template archived: {0}")]
    TemplateArchived(String),
    #[error("step {0} has no approvers")]
    EmptyStep(usize),
    #[error("approval is not pending (status={0})")]
    NotPending(String),
    #[error("actor is not a pending approver of the current step")]
    NotCurrentApprover,
    #[error("current step has no pending approver row")]
    NoPendingStepRow,
    #[error("transfer target must differ from current approver")]
    TransferTargetUnchanged,
    #[error("actor is not the applicant")]
    NotApplicant,
}

/// 发起审批入参（重塑自 EOS `CreateApprovalRequest`·删 org 字段）。
#[derive(Debug, Clone)]
pub struct NewApprovalInput {
    pub title: String,
    pub applicant: PrincipalRef,
    pub form_data: serde_json::Value,
}

/// 某审批人对当前步的决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepDecision {
    Approve,
    Reject,
}

/// 一次决策推进后的实例新态 + 受影响步骤行（供 store 落库）。
#[derive(Debug, Clone)]
pub struct StepOutcome {
    /// 推进后的实例（status / current_step_index / decided_at 已更新）。
    pub instance: ApprovalInstance,
    /// 被本次决策直接改写的步骤行（含状态/comment/acted_at）。
    pub changed_steps: Vec<ApprovalStep>,
}

/// 从模板构建审批实例 + 步骤行（重塑自 EOS create_approval 链构建）。
///
/// 会签 / 或签步展开成同 step_index 下多行（每审批人一行）。step_index 0 的所有行起
/// `Pending`，其余 `Waiting`。模板必须 active 且至少一步、每步至少一审批人。
pub fn build_chain(
    template: &ApprovalTemplate,
    input: NewApprovalInput,
) -> Result<(ApprovalInstance, Vec<ApprovalStep>), ApprovalEngineError> {
    use crate::model::ApprovalTemplateStatus;
    if template.status == ApprovalTemplateStatus::Archived {
        return Err(ApprovalEngineError::TemplateArchived(
            template.template_key.clone(),
        ));
    }
    if template.steps.is_empty() {
        return Err(ApprovalEngineError::EmptyTemplate);
    }
    for step in &template.steps {
        if step.approvers.is_empty() {
            return Err(ApprovalEngineError::EmptyStep(step.step_index));
        }
    }

    let now = Utc::now();
    let approval_id = format!("appr-{}", Uuid::new_v4());
    let total_steps = template.steps.len();
    let template_snapshot = serde_json::json!({
        "template_id": template.template_id,
        "template_key": template.template_key,
        "template_version": template.template_version,
        "name": template.name,
        "steps": template.steps,
        "captured_at": now,
    });

    let instance = ApprovalInstance {
        approval_id: approval_id.clone(),
        organization_id: template.organization_id.clone(),
        title: input.title,
        template_id: template.template_id.clone(),
        template_key: template.template_key.clone(),
        template_version: template.template_version,
        status: ApprovalStatus::Pending,
        applicant: input.applicant,
        current_step_index: 0,
        total_steps,
        form_data: input.form_data,
        template_snapshot,
        form_schema_snapshot: template.form_schema.clone(),
        decision_comment: None,
        created_at: now,
        updated_at: now,
        decided_at: None,
    };

    let mut steps = Vec::new();
    for spec in &template.steps {
        for approver in &spec.approvers {
            steps.push(ApprovalStep {
                step_id: format!("apprs-{}", Uuid::new_v4()),
                approval_id: approval_id.clone(),
                organization_id: template.organization_id.clone(),
                step_index: spec.step_index,
                sign_mode: spec.sign_mode,
                approver: approver.clone(),
                status: if spec.step_index == 0 {
                    ApprovalStepStatus::Pending
                } else {
                    ApprovalStepStatus::Waiting
                },
                comment: None,
                acted_at: None,
                created_at: now,
            });
        }
    }
    Ok((instance, steps))
}

/// 推进一次决策（approve / reject）。
///
/// 重塑自 EOS `process_approval`：
/// - 校实例 pending、actor 是当前步某 pending 审批人。
/// - 写本审批人那行（approved / rejected + comment + acted_at）。
/// - 按本步 SignMode 聚合判定：
///   - reject（顺签 / 会签 / 或签同样规则 EOS 未深建·此处单租户定义）：会签 All / 顺签 → 整单 rejected；
///     或签 Any → 仅当本步全部审批人都已拒绝才整单 rejected，否则本步继续等其余人。
///   - approve：会签 All / 顺签 → 本步全部 approved 才推进；或签 Any → 任一 approved 即推进
///     （其余本步 pending 兄弟行转 cancelled）。
/// - 推进 = current_step_index+1，下一步全部行 Waiting→Pending；已是末步 → 整单 approved。
///
/// `all_steps` 必须是该实例的全部步骤行（含各 step_index 的全部审批人行）。
pub fn apply_decision(
    instance: &ApprovalInstance,
    all_steps: &[ApprovalStep],
    actor: &PrincipalRef,
    decision: StepDecision,
    comment: Option<String>,
) -> Result<StepOutcome, ApprovalEngineError> {
    if instance.status != ApprovalStatus::Pending {
        return Err(ApprovalEngineError::NotPending(
            instance.status.as_str().to_string(),
        ));
    }
    let cur = instance.current_step_index;

    // 找 actor 在当前步的 pending 行。
    let acted_row = all_steps
        .iter()
        .find(|s| {
            s.step_index == cur
                && s.status == ApprovalStepStatus::Pending
                && s.approver.matches(actor)
        })
        .ok_or(ApprovalEngineError::NotCurrentApprover)?;

    let now = Utc::now();
    let mut changed_steps: Vec<ApprovalStep> = Vec::new();

    // 当前步全部行（用于会签 / 或签聚合）。
    let cur_rows: Vec<&ApprovalStep> = all_steps.iter().filter(|s| s.step_index == cur).collect();
    let sign_mode = acted_row.sign_mode;

    // 写 actor 那行。
    let mut acted = acted_row.clone();
    acted.status = match decision {
        StepDecision::Approve => ApprovalStepStatus::Approved,
        StepDecision::Reject => ApprovalStepStatus::Rejected,
    };
    acted.comment = comment.clone();
    acted.acted_at = Some(now);

    // 聚合本步其余 pending 行（除 actor 那行外）的当前态。
    let other_pending: Vec<&ApprovalStep> = cur_rows
        .iter()
        .filter(|s| s.step_id != acted.step_id && s.status == ApprovalStepStatus::Pending)
        .copied()
        .collect();
    let other_approved = cur_rows
        .iter()
        .any(|s| s.step_id != acted.step_id && s.status == ApprovalStepStatus::Approved);

    let mut new_instance = instance.clone();
    new_instance.updated_at = now;

    let step_resolved: Option<StepDecision> = match (decision, sign_mode) {
        // 拒绝：会签 / 顺签 → 本步即拒（整单拒）。
        (StepDecision::Reject, SignMode::All) | (StepDecision::Reject, SignMode::Sequential) => {
            Some(StepDecision::Reject)
        }
        // 或签拒绝：仅当本步再无 pending 行（全部已拒）才本步拒。
        (StepDecision::Reject, SignMode::Any) => {
            if other_pending.is_empty() {
                Some(StepDecision::Reject)
            } else {
                None // 本步继续等其余人
            }
        }
        // 或签通过：任一通过即本步过（其余 pending 兄弟转 cancelled）。
        (StepDecision::Approve, SignMode::Any) => Some(StepDecision::Approve),
        // 会签 / 顺签通过：需本步无其余 pending（全部已 approved）才本步过。
        (StepDecision::Approve, SignMode::All) | (StepDecision::Approve, SignMode::Sequential) => {
            if other_pending.is_empty() {
                Some(StepDecision::Approve)
            } else {
                None // 还有人没签
            }
        }
    };

    changed_steps.push(acted);

    match step_resolved {
        None => {
            // 本步未决（会签等其余人 / 或签等其余人拒）。实例仍 pending·不动 current_step_index。
        }
        Some(StepDecision::Reject) => {
            // 整单拒绝：本步其余 pending 行 + 后续步全部行转 cancelled。
            new_instance.status = ApprovalStatus::Rejected;
            new_instance.decision_comment = comment.clone();
            new_instance.decided_at = Some(now);
            for s in all_steps {
                let is_acted = changed_steps.iter().any(|c| c.step_id == s.step_id);
                if is_acted {
                    continue;
                }
                if !s.status.is_terminal() {
                    let mut c = s.clone();
                    c.status = ApprovalStepStatus::Cancelled;
                    changed_steps.push(c);
                }
            }
        }
        Some(StepDecision::Approve) => {
            // 或签通过：本步其余 pending 兄弟转 cancelled（已无效）。
            if matches!(sign_mode, SignMode::Any) {
                for s in &other_pending {
                    let mut c = (*s).clone();
                    c.status = ApprovalStepStatus::Cancelled;
                    changed_steps.push(c);
                }
            }
            let next_index = cur + 1;
            if next_index < instance.total_steps {
                // 推进下一步：下一步全部行 Waiting→Pending。
                new_instance.current_step_index = next_index;
                for s in all_steps {
                    if s.step_index == next_index && s.status == ApprovalStepStatus::Waiting {
                        let mut c = s.clone();
                        c.status = ApprovalStepStatus::Pending;
                        changed_steps.push(c);
                    }
                }
            } else {
                // 末步通过 → 整单通过。
                new_instance.status = ApprovalStatus::Approved;
                new_instance.decision_comment = comment.clone();
                new_instance.decided_at = Some(now);
            }
            let _ = other_approved; // 聚合信息保留（未来扩展用）
        }
    }

    Ok(StepOutcome {
        instance: new_instance,
        changed_steps,
    })
}

/// 转审：把当前步某 pending 审批人行的审批人换成 target（重塑自 EOS `transfer_approval`）。
///
/// 校：实例 pending、actor 是当前步某 pending 审批人、target ≠ actor。返回被改写的步骤行
/// （审批人换成 target·状态仍 pending）+ 不变的实例（仅 updated_at 刷新）。
pub fn apply_transfer(
    instance: &ApprovalInstance,
    all_steps: &[ApprovalStep],
    actor: &PrincipalRef,
    target: &PrincipalRef,
    comment: Option<String>,
) -> Result<StepOutcome, ApprovalEngineError> {
    if instance.status != ApprovalStatus::Pending {
        return Err(ApprovalEngineError::NotPending(
            instance.status.as_str().to_string(),
        ));
    }
    if target.matches(actor) {
        return Err(ApprovalEngineError::TransferTargetUnchanged);
    }
    let cur = instance.current_step_index;
    let row = all_steps
        .iter()
        .find(|s| {
            s.step_index == cur
                && s.status == ApprovalStepStatus::Pending
                && s.approver.matches(actor)
        })
        .ok_or(ApprovalEngineError::NotCurrentApprover)?;
    let now = Utc::now();
    let mut moved = row.clone();
    moved.approver = target.clone();
    moved.comment = comment;
    // 状态仍 pending（只换人不决策）。
    let mut new_instance = instance.clone();
    new_instance.updated_at = now;
    Ok(StepOutcome {
        instance: new_instance,
        changed_steps: vec![moved],
    })
}

/// 加签：在当前步后**新插一步**单审批人顺签（重塑自 EOS `add_approval_sign`）。
///
/// EOS 在 approver_chain 当前步后 insert 一个 approver 并标 waiting。本 crate 同义：返回一条
/// 新步骤行（step_index = current+1·status Waiting·sign_mode Sequential），并把原 current+1
/// 起的后续步骤行 step_index 全部 +1（顺延）。返回 (新插行, 需顺延的旧行新态)。
///
/// 校：实例 pending、actor 是当前步某 pending 审批人。
pub fn apply_add_sign(
    instance: &ApprovalInstance,
    all_steps: &[ApprovalStep],
    actor: &PrincipalRef,
    added_approver: &PrincipalRef,
    comment: Option<String>,
) -> Result<(ApprovalInstance, ApprovalStep, Vec<ApprovalStep>), ApprovalEngineError> {
    if instance.status != ApprovalStatus::Pending {
        return Err(ApprovalEngineError::NotPending(
            instance.status.as_str().to_string(),
        ));
    }
    let cur = instance.current_step_index;
    let _row = all_steps
        .iter()
        .find(|s| {
            s.step_index == cur
                && s.status == ApprovalStepStatus::Pending
                && s.approver.matches(actor)
        })
        .ok_or(ApprovalEngineError::NotCurrentApprover)?;
    let now = Utc::now();
    let insert_index = cur + 1;

    // 顺延原 insert_index 起的后续步骤行（step_index +1）。
    let mut shifted = Vec::new();
    for s in all_steps {
        if s.step_index >= insert_index {
            let mut c = s.clone();
            c.step_index = s.step_index + 1;
            shifted.push(c);
        }
    }
    let inserted = ApprovalStep {
        step_id: format!("apprs-{}", Uuid::new_v4()),
        approval_id: instance.approval_id.clone(),
        organization_id: instance.organization_id.clone(),
        step_index: insert_index,
        sign_mode: SignMode::Sequential,
        approver: added_approver.clone(),
        status: ApprovalStepStatus::Waiting,
        comment,
        acted_at: None,
        created_at: now,
    };
    let mut new_instance = instance.clone();
    new_instance.total_steps += 1;
    new_instance.updated_at = now;
    Ok((new_instance, inserted, shifted))
}

/// 撤回：发起人撤回（重塑自 EOS `withdraw_approval`）。
///
/// 校：实例 pending、actor 是发起人。返回 withdrawn 实例 + 全部非终态步骤行转 cancelled。
pub fn apply_withdraw(
    instance: &ApprovalInstance,
    all_steps: &[ApprovalStep],
    actor: &PrincipalRef,
    comment: Option<String>,
) -> Result<StepOutcome, ApprovalEngineError> {
    if instance.status != ApprovalStatus::Pending {
        return Err(ApprovalEngineError::NotPending(
            instance.status.as_str().to_string(),
        ));
    }
    if !instance.applicant.matches(actor) {
        return Err(ApprovalEngineError::NotApplicant);
    }
    let now = Utc::now();
    let mut new_instance = instance.clone();
    new_instance.status = ApprovalStatus::Withdrawn;
    new_instance.decision_comment = comment.clone();
    new_instance.updated_at = now;
    new_instance.decided_at = Some(now);

    let cur = instance.current_step_index;
    let cancelled: Vec<ApprovalStep> = all_steps
        .iter()
        .filter(|s| !s.status.is_terminal())
        .map(|s| {
            let mut c = s.clone();
            c.status = ApprovalStepStatus::Cancelled;
            if s.step_index == cur {
                c.comment = comment.clone();
                c.acted_at = Some(now);
            }
            c
        })
        .collect();
    Ok(StepOutcome {
        instance: new_instance,
        changed_steps: cancelled,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ApprovalTemplateStatus, TemplateStepSpec};

    fn tmpl(steps: Vec<TemplateStepSpec>) -> ApprovalTemplate {
        let now = Utc::now();
        ApprovalTemplate {
            template_id: "tpl-1".into(),
            organization_id: "org-acme".into(),
            template_key: "expense".into(),
            template_version: 1,
            name: "报销审批".into(),
            status: ApprovalTemplateStatus::Active,
            steps,
            form_schema: None,
            created_by: PrincipalRef::person("admin"),
            created_at: now,
            updated_at: now,
            archived_at: None,
        }
    }

    fn input() -> NewApprovalInput {
        NewApprovalInput {
            title: "报销 100".into(),
            applicant: PrincipalRef::person("alice"),
            form_data: serde_json::json!({"amount": 100}),
        }
    }

    #[test]
    fn build_chain_rejects_empty_and_archived() {
        assert_eq!(
            build_chain(&tmpl(vec![]), input()).unwrap_err(),
            ApprovalEngineError::EmptyTemplate
        );
        let mut archived = tmpl(vec![TemplateStepSpec::sequential(
            0,
            PrincipalRef::person("bob"),
        )]);
        archived.status = ApprovalTemplateStatus::Archived;
        assert!(matches!(
            build_chain(&archived, input()).unwrap_err(),
            ApprovalEngineError::TemplateArchived(_)
        ));
    }

    #[test]
    fn build_chain_first_step_pending_rest_waiting() {
        let t = tmpl(vec![
            TemplateStepSpec::sequential(0, PrincipalRef::person("bob")),
            TemplateStepSpec::sequential(1, PrincipalRef::person("carol")),
        ]);
        let (inst, steps) = build_chain(&t, input()).unwrap();
        assert_eq!(inst.status, ApprovalStatus::Pending);
        assert_eq!(inst.current_step_index, 0);
        assert_eq!(inst.total_steps, 2);
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].status, ApprovalStepStatus::Pending);
        assert_eq!(steps[1].status, ApprovalStepStatus::Waiting);
    }

    #[test]
    fn sequential_two_step_approve_advances_then_completes() {
        let t = tmpl(vec![
            TemplateStepSpec::sequential(0, PrincipalRef::person("bob")),
            TemplateStepSpec::sequential(1, PrincipalRef::person("carol")),
        ]);
        let (inst, steps) = build_chain(&t, input()).unwrap();
        // bob 通过 step0 → 推进到 step1
        let out = apply_decision(
            &inst,
            &steps,
            &PrincipalRef::person("bob"),
            StepDecision::Approve,
            Some("ok".into()),
        )
        .unwrap();
        assert_eq!(out.instance.status, ApprovalStatus::Pending);
        assert_eq!(out.instance.current_step_index, 1);
        // step1 行被改 pending
        assert!(out
            .changed_steps
            .iter()
            .any(|s| s.step_index == 1 && s.status == ApprovalStepStatus::Pending));

        // 合并新态后 carol 通过 step1 → 整单通过
        let merged = merge(&steps, &out.changed_steps);
        let out2 = apply_decision(
            &out.instance,
            &merged,
            &PrincipalRef::person("carol"),
            StepDecision::Approve,
            None,
        )
        .unwrap();
        assert_eq!(out2.instance.status, ApprovalStatus::Approved);
        assert!(out2.instance.decided_at.is_some());
    }

    #[test]
    fn wrong_approver_rejected() {
        let t = tmpl(vec![TemplateStepSpec::sequential(
            0,
            PrincipalRef::person("bob"),
        )]);
        let (inst, steps) = build_chain(&t, input()).unwrap();
        let err = apply_decision(
            &inst,
            &steps,
            &PrincipalRef::person("eve"),
            StepDecision::Approve,
            None,
        )
        .unwrap_err();
        assert_eq!(err, ApprovalEngineError::NotCurrentApprover);
    }

    #[test]
    fn reject_terminates_and_cancels_downstream() {
        let t = tmpl(vec![
            TemplateStepSpec::sequential(0, PrincipalRef::person("bob")),
            TemplateStepSpec::sequential(1, PrincipalRef::person("carol")),
        ]);
        let (inst, steps) = build_chain(&t, input()).unwrap();
        let out = apply_decision(
            &inst,
            &steps,
            &PrincipalRef::person("bob"),
            StepDecision::Reject,
            Some("驳回".into()),
        )
        .unwrap();
        assert_eq!(out.instance.status, ApprovalStatus::Rejected);
        // 下游 step1 被 cancelled
        assert!(out
            .changed_steps
            .iter()
            .any(|s| s.step_index == 1 && s.status == ApprovalStepStatus::Cancelled));
    }

    #[test]
    fn countersign_all_needs_everyone() {
        // step0 会签：bob + carol 全签才过
        let t = tmpl(vec![TemplateStepSpec::all(
            0,
            vec![PrincipalRef::person("bob"), PrincipalRef::person("carol")],
        )]);
        let (inst, steps) = build_chain(&t, input()).unwrap();
        assert_eq!(steps.len(), 2);
        // bob 先签 → 本步未决（等 carol）
        let out = apply_decision(
            &inst,
            &steps,
            &PrincipalRef::person("bob"),
            StepDecision::Approve,
            None,
        )
        .unwrap();
        assert_eq!(out.instance.status, ApprovalStatus::Pending);
        let merged = merge(&steps, &out.changed_steps);
        // carol 再签 → 末步且会签全过 → 整单通过
        let out2 = apply_decision(
            &out.instance,
            &merged,
            &PrincipalRef::person("carol"),
            StepDecision::Approve,
            None,
        )
        .unwrap();
        assert_eq!(out2.instance.status, ApprovalStatus::Approved);
    }

    #[test]
    fn countersign_all_any_reject_fails_whole() {
        let t = tmpl(vec![TemplateStepSpec::all(
            0,
            vec![PrincipalRef::person("bob"), PrincipalRef::person("carol")],
        )]);
        let (inst, steps) = build_chain(&t, input()).unwrap();
        // bob 拒 → 会签任一拒即整单拒
        let out = apply_decision(
            &inst,
            &steps,
            &PrincipalRef::person("bob"),
            StepDecision::Reject,
            None,
        )
        .unwrap();
        assert_eq!(out.instance.status, ApprovalStatus::Rejected);
        // carol 那行被 cancelled
        assert!(out
            .changed_steps
            .iter()
            .any(|s| s.approver.matches(&PrincipalRef::person("carol"))
                && s.status == ApprovalStepStatus::Cancelled));
    }

    #[test]
    fn or_sign_any_one_approves_passes() {
        // step0 或签：bob 或 carol 任一过即过
        let t = tmpl(vec![TemplateStepSpec::any(
            0,
            vec![PrincipalRef::person("bob"), PrincipalRef::person("carol")],
        )]);
        let (inst, steps) = build_chain(&t, input()).unwrap();
        let out = apply_decision(
            &inst,
            &steps,
            &PrincipalRef::person("bob"),
            StepDecision::Approve,
            None,
        )
        .unwrap();
        // 末步或签任一过 → 整单通过
        assert_eq!(out.instance.status, ApprovalStatus::Approved);
        // carol 那行被 cancelled（或签已无意义）
        assert!(out
            .changed_steps
            .iter()
            .any(|s| s.approver.matches(&PrincipalRef::person("carol"))
                && s.status == ApprovalStepStatus::Cancelled));
    }

    #[test]
    fn or_sign_one_reject_still_waits() {
        let t = tmpl(vec![TemplateStepSpec::any(
            0,
            vec![PrincipalRef::person("bob"), PrincipalRef::person("carol")],
        )]);
        let (inst, steps) = build_chain(&t, input()).unwrap();
        // bob 拒 → 或签还有 carol pending → 本步未决·整单仍 pending
        let out = apply_decision(
            &inst,
            &steps,
            &PrincipalRef::person("bob"),
            StepDecision::Reject,
            None,
        )
        .unwrap();
        assert_eq!(out.instance.status, ApprovalStatus::Pending);
        let merged = merge(&steps, &out.changed_steps);
        // carol 也拒 → 或签全拒 → 整单拒
        let out2 = apply_decision(
            &out.instance,
            &merged,
            &PrincipalRef::person("carol"),
            StepDecision::Reject,
            None,
        )
        .unwrap();
        assert_eq!(out2.instance.status, ApprovalStatus::Rejected);
    }

    #[test]
    fn transfer_swaps_current_approver() {
        let t = tmpl(vec![TemplateStepSpec::sequential(
            0,
            PrincipalRef::person("bob"),
        )]);
        let (inst, steps) = build_chain(&t, input()).unwrap();
        let out = apply_transfer(
            &inst,
            &steps,
            &PrincipalRef::person("bob"),
            &PrincipalRef::person("dave"),
            Some("转给 dave".into()),
        )
        .unwrap();
        let moved = &out.changed_steps[0];
        assert!(moved.approver.matches(&PrincipalRef::person("dave")));
        assert_eq!(moved.status, ApprovalStepStatus::Pending);
        // 转给自己被拒
        let err = apply_transfer(
            &inst,
            &steps,
            &PrincipalRef::person("bob"),
            &PrincipalRef::person("bob"),
            None,
        )
        .unwrap_err();
        assert_eq!(err, ApprovalEngineError::TransferTargetUnchanged);
    }

    #[test]
    fn add_sign_inserts_step_and_shifts() {
        let t = tmpl(vec![
            TemplateStepSpec::sequential(0, PrincipalRef::person("bob")),
            TemplateStepSpec::sequential(1, PrincipalRef::person("carol")),
        ]);
        let (inst, steps) = build_chain(&t, input()).unwrap();
        let (new_inst, inserted, shifted) = apply_add_sign(
            &inst,
            &steps,
            &PrincipalRef::person("bob"),
            &PrincipalRef::person("frank"),
            None,
        )
        .unwrap();
        assert_eq!(new_inst.total_steps, 3);
        assert_eq!(inserted.step_index, 1);
        assert_eq!(inserted.status, ApprovalStepStatus::Waiting);
        // 原 step1 (carol) 顺延到 step2
        assert!(shifted
            .iter()
            .any(|s| s.approver.matches(&PrincipalRef::person("carol")) && s.step_index == 2));
    }

    #[test]
    fn withdraw_by_applicant_only() {
        let t = tmpl(vec![TemplateStepSpec::sequential(
            0,
            PrincipalRef::person("bob"),
        )]);
        let (inst, steps) = build_chain(&t, input()).unwrap();
        // 非发起人撤回被拒
        let err = apply_withdraw(&inst, &steps, &PrincipalRef::person("bob"), None).unwrap_err();
        assert_eq!(err, ApprovalEngineError::NotApplicant);
        // 发起人 alice 撤回 → withdrawn + 步骤 cancelled
        let out =
            apply_withdraw(&inst, &steps, &PrincipalRef::person("alice"), Some("撤回".into()))
                .unwrap();
        assert_eq!(out.instance.status, ApprovalStatus::Withdrawn);
        assert!(out
            .changed_steps
            .iter()
            .all(|s| s.status == ApprovalStepStatus::Cancelled));
    }

    #[test]
    fn decision_on_terminal_rejected() {
        let t = tmpl(vec![TemplateStepSpec::sequential(
            0,
            PrincipalRef::person("bob"),
        )]);
        let (mut inst, steps) = build_chain(&t, input()).unwrap();
        inst.status = ApprovalStatus::Approved;
        let err = apply_decision(
            &inst,
            &steps,
            &PrincipalRef::person("bob"),
            StepDecision::Approve,
            None,
        )
        .unwrap_err();
        assert!(matches!(err, ApprovalEngineError::NotPending(_)));
    }

    /// 测试辅助：把 changed_steps 覆盖进 base（按 step_id），模拟落库后重读。
    fn merge(base: &[ApprovalStep], changed: &[ApprovalStep]) -> Vec<ApprovalStep> {
        base.iter()
            .map(|b| {
                changed
                    .iter()
                    .find(|c| c.step_id == b.step_id)
                    .cloned()
                    .unwrap_or_else(|| b.clone())
            })
            .collect()
    }
}
