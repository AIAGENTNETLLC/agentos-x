//! office-approval — AgentOS X 办公套件 · 审批引擎（A-10 重塑搬）。
//!
//! 提取自 EOS control-plane 审批领域（migration `0007_workflow_approvals` ~ `0016_approval_action_idempotency`
//! + `0048_approval_collaboration`），**删多租户 org 外壳**重塑成单机单租户：
//!
//! - EOS 是多租户 SaaS：每函数带 `organization_id` + `WHERE organization_id = $n` 过滤、
//!   每步审批人需校验是组织活跃成员、跨 Root↔Customer 同步。
//! - AgentOS X 是**单机单租户**：`organization_id` 退化为 [`office_suite_core::InstanceContext`]
//!   的实例级常量，整个镜像就是一个组织；不做跨租户过滤、不做成员校验（成员域是 HR crate 的事，
//!   审批只认 principal_ref 不自己查成员表）。
//!
//! # 模块
//! - [`model`]：领域类型（principal_ref / 状态枚举 / 模板 / 实例 / 步骤 / 评论 / 证据）+
//!   **状态机合法性校验**（[`model::ApprovalStatus::can_transition_to`] /
//!   [`model::ApprovalStepStatus`]）。纯类型 + 纯函数·无 DB 依赖·可单测。
//! - [`engine`]：审批引擎纯逻辑（从模板构建审批链与步骤·approve 推进/会签或签判定·
//!   reject 终止·transfer 转审·add_sign 加签·withdraw 撤回）。纯函数式状态推进·输入旧态出新态·
//!   不碰 DB·便于单测状态机合法/非法转移。
//! - [`store`]：内置 PG `approval` schema 持久化（CRUD + 状态事件留痕 + 评论 + 证据·
//!   `sqlx::query` 运行时检查·禁 `query!` 编译期宏·对齐 office-ledger 风格）。
//! - [`capability`]：审批能力注册（让 agent 自知"我能发起/审批/转审/加签/催办"）。
//!
//! # 重塑取舍（诚实标注·EOS 源未生产验证）
//! - **搬（领域逻辑重塑）**：状态机（pending/approved/rejected/withdrawn + 步骤
//!   pending/waiting/approved/rejected/cancelled）、approve 推进下一步或终结、reject 终止、
//!   transfer 替换当前审批人、add_sign 当前步后插入审批人、withdraw 撤回并取消未决步骤——
//!   这些直接对照 EOS `app.rs` `process_approval`/`transfer_approval`/`add_approval_sign`/
//!   `withdraw_approval` 重塑。
//! - **桩 / 简化（EOS 未深建）**：EOS 把每步审批链建成**单审批人顺序链**，会签（全签）/或签（任一签）
//!   并未在 EOS 步骤模型里建模。本 crate 在**步骤级**显式补 [`model::SignMode`]
//!   （顺签 Sequential / 会签 All / 或签 Any），一步可挂多审批人，推进判定按 SignMode。
//!   这是对 EOS 模型的**增强重塑**（单机单租户趁 0 数据做对·施工方案"结构性收敛趁早"）。
//! - **删（多租户外壳）**：org WHERE 过滤、组织成员活跃校验、Root↔Customer 同步、
//!   多租户 idempotency 复合主键（单机串行无并发租户竞争·保留可选 idempotency_key 留痕但不做复合租户键）。
//!
//! # schema 策略
//! 独立 `approval` schema（同内置 PG 进程·与 office/fapiao/gating/memory 隔离）。
//! 首启幂等自建（[`store::ApprovalStore::ensure_schema`]·与 `migrations/0001_approval_schema.sql` 一致）。

pub mod capability;
pub mod engine;
pub mod model;
pub mod store;

pub use capability::register_approval_capabilities;
pub use engine::{
    build_chain, ApprovalEngineError, NewApprovalInput, StepDecision, StepOutcome,
};
pub use model::{
    ApprovalComment, ApprovalEvidence, ApprovalInstance, ApprovalStatus, ApprovalStep,
    ApprovalStepStatus, ApprovalTemplate, ApprovalTemplateStatus, PrincipalRef, SignMode,
    TemplateStepSpec,
};
pub use store::{ApprovalStore, ApprovalStoreError, APPROVAL_SCHEMA};

// ===================== 统一 dispatch 入口 =====================

/// 审批域 dispatch（capability id → store 方法）。
///
/// 签名锁死（三组子 agent 一致·不许改）：
/// ```text
/// pub async fn dispatch(
///     cap_id: &str,
///     args: serde_json::Value,
///     ctx: &office_suite_core::InstanceContext,
///     backend: &office_suite_core::OfficePgBackend,
/// ) -> Result<serde_json::Value, office_suite_core::OfficeDispatchError>
/// ```
///
/// 支持的 capability id（对应 [`capability::capability_ids`]）：
/// - `office.approval.submit`         → `ApprovalStore::create_approval`
/// - `office.approval.decide`         → `ApprovalStore::decide`
/// - `office.approval.transfer`       → `ApprovalStore::transfer`
/// - `office.approval.add_sign`       → `ApprovalStore::add_sign`
/// - `office.approval.withdraw`       → `ApprovalStore::withdraw`
/// - `office.approval.remind`         → `ApprovalStore::remind`
/// - `office.approval.manage_template`→ `ApprovalStore::create_template` / `update_template` / `archive_template`
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &office_suite_core::InstanceContext,
    backend: &office_suite_core::OfficePgBackend,
) -> Result<serde_json::Value, office_suite_core::OfficeDispatchError> {
    use capability::capability_ids;
    use office_suite_core::OfficeDispatchError;
    let pool = backend.pool().clone();
    let store = ApprovalStore::new(pool, ctx);

    match cap_id {
        capability_ids::SUBMIT => {
            // args: { template_key, title, applicant: {principal_id, principal_type}, form_data? }
            #[derive(serde::Deserialize)]
            struct SubmitArgs {
                template_key: String,
                title: String,
                applicant: PrincipalRefWire,
                #[serde(default)]
                form_data: serde_json::Value,
            }
            let a: SubmitArgs = serde_json::from_value(args)?;
            let input = NewApprovalInput {
                title: a.title,
                applicant: PrincipalRef::new(a.applicant.principal_id, a.applicant.principal_type),
                form_data: a.form_data,
            };
            let inst = store
                .create_approval(&a.template_key, input)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(inst)?)
        }

        capability_ids::DECIDE => {
            // args: { approval_id, actor: {...}, decision: "approve"|"reject", comment? }
            #[derive(serde::Deserialize)]
            struct DecideArgs {
                approval_id: String,
                actor: PrincipalRefWire,
                decision: String,
                comment: Option<String>,
            }
            let a: DecideArgs = serde_json::from_value(args)?;
            let decision = match a.decision.as_str() {
                "approve" => StepDecision::Approve,
                "reject" => StepDecision::Reject,
                other => {
                    return Err(OfficeDispatchError::Validation(format!(
                        "unknown decision: {other}; must be 'approve' or 'reject'"
                    )))
                }
            };
            let inst = store
                .decide(
                    &a.approval_id,
                    &PrincipalRef::new(a.actor.principal_id, a.actor.principal_type),
                    decision,
                    a.comment,
                )
                .await
                .map_err(|e| match e {
                    ApprovalStoreError::Engine(_) => OfficeDispatchError::Engine(e.to_string()),
                    ApprovalStoreError::Validation(msg) => OfficeDispatchError::Validation(msg),
                    _ => OfficeDispatchError::Store(e.to_string()),
                })?;
            Ok(serde_json::to_value(inst)?)
        }

        capability_ids::TRANSFER => {
            // args: { approval_id, actor: {...}, target: {...}, comment? }
            #[derive(serde::Deserialize)]
            struct TransferArgs {
                approval_id: String,
                actor: PrincipalRefWire,
                target: PrincipalRefWire,
                comment: Option<String>,
            }
            let a: TransferArgs = serde_json::from_value(args)?;
            let inst = store
                .transfer(
                    &a.approval_id,
                    &PrincipalRef::new(a.actor.principal_id, a.actor.principal_type),
                    &PrincipalRef::new(a.target.principal_id, a.target.principal_type),
                    a.comment,
                )
                .await
                .map_err(|e| match e {
                    ApprovalStoreError::Engine(_) => OfficeDispatchError::Engine(e.to_string()),
                    ApprovalStoreError::Validation(msg) => OfficeDispatchError::Validation(msg),
                    _ => OfficeDispatchError::Store(e.to_string()),
                })?;
            Ok(serde_json::to_value(inst)?)
        }

        capability_ids::ADD_SIGN => {
            // args: { approval_id, actor: {...}, added_approver: {...}, comment? }
            #[derive(serde::Deserialize)]
            struct AddSignArgs {
                approval_id: String,
                actor: PrincipalRefWire,
                added_approver: PrincipalRefWire,
                comment: Option<String>,
            }
            let a: AddSignArgs = serde_json::from_value(args)?;
            let inst = store
                .add_sign(
                    &a.approval_id,
                    &PrincipalRef::new(a.actor.principal_id, a.actor.principal_type),
                    &PrincipalRef::new(
                        a.added_approver.principal_id,
                        a.added_approver.principal_type,
                    ),
                    a.comment,
                )
                .await
                .map_err(|e| match e {
                    ApprovalStoreError::Engine(_) => OfficeDispatchError::Engine(e.to_string()),
                    ApprovalStoreError::Validation(msg) => OfficeDispatchError::Validation(msg),
                    _ => OfficeDispatchError::Store(e.to_string()),
                })?;
            Ok(serde_json::to_value(inst)?)
        }

        capability_ids::WITHDRAW => {
            // args: { approval_id, actor: {...}, comment? }
            #[derive(serde::Deserialize)]
            struct WithdrawArgs {
                approval_id: String,
                actor: PrincipalRefWire,
                comment: Option<String>,
            }
            let a: WithdrawArgs = serde_json::from_value(args)?;
            let inst = store
                .withdraw(
                    &a.approval_id,
                    &PrincipalRef::new(a.actor.principal_id, a.actor.principal_type),
                    a.comment,
                )
                .await
                .map_err(|e| match e {
                    ApprovalStoreError::Engine(_) => OfficeDispatchError::Engine(e.to_string()),
                    ApprovalStoreError::Validation(msg) => OfficeDispatchError::Validation(msg),
                    _ => OfficeDispatchError::Store(e.to_string()),
                })?;
            Ok(serde_json::to_value(inst)?)
        }

        capability_ids::REMIND => {
            // args: { approval_id, actor: {...}, note? }
            #[derive(serde::Deserialize)]
            struct RemindArgs {
                approval_id: String,
                actor: PrincipalRefWire,
                note: Option<String>,
            }
            let a: RemindArgs = serde_json::from_value(args)?;
            let inst = store
                .remind(
                    &a.approval_id,
                    &PrincipalRef::new(a.actor.principal_id, a.actor.principal_type),
                    a.note.as_deref(),
                )
                .await
                .map_err(|e| match e {
                    ApprovalStoreError::Validation(msg) => OfficeDispatchError::Validation(msg),
                    _ => OfficeDispatchError::Store(e.to_string()),
                })?;
            Ok(serde_json::to_value(inst)?)
        }

        capability_ids::MANAGE_TEMPLATE => {
            // args: { action: "create"|"update"|"archive", template_key, name?, steps?, form_schema?, created_by? }
            #[derive(serde::Deserialize)]
            struct ManageTemplateArgs {
                action: String,
                template_key: String,
                name: Option<String>,
                #[serde(default)]
                steps: Option<Vec<TemplateStepSpec>>,
                form_schema: Option<serde_json::Value>,
                created_by: Option<PrincipalRefWire>,
            }
            let a: ManageTemplateArgs = serde_json::from_value(args)?;
            match a.action.as_str() {
                "create" => {
                    let name = a
                        .name
                        .ok_or_else(|| OfficeDispatchError::Validation("name required for create".into()))?;
                    let steps = a
                        .steps
                        .ok_or_else(|| OfficeDispatchError::Validation("steps required for create".into()))?;
                    let created_by_wire = a
                        .created_by
                        .ok_or_else(|| OfficeDispatchError::Validation("created_by required for create".into()))?;
                    let created_by = PrincipalRef::new(
                        created_by_wire.principal_id,
                        created_by_wire.principal_type,
                    );
                    let tpl = store
                        .create_template(&a.template_key, &name, steps, a.form_schema, &created_by)
                        .await
                        .map_err(|e| match e {
                            ApprovalStoreError::Validation(msg) => OfficeDispatchError::Validation(msg),
                            _ => OfficeDispatchError::Store(e.to_string()),
                        })?;
                    Ok(serde_json::to_value(tpl)?)
                }
                "update" => {
                    let name = a
                        .name
                        .ok_or_else(|| OfficeDispatchError::Validation("name required for update".into()))?;
                    let steps = a
                        .steps
                        .ok_or_else(|| OfficeDispatchError::Validation("steps required for update".into()))?;
                    let tpl = store
                        .update_template(&a.template_key, &name, steps, a.form_schema)
                        .await
                        .map_err(|e| match e {
                            ApprovalStoreError::Validation(msg) => OfficeDispatchError::Validation(msg),
                            _ => OfficeDispatchError::Store(e.to_string()),
                        })?;
                    Ok(serde_json::to_value(tpl)?)
                }
                "archive" => {
                    store
                        .archive_template(&a.template_key)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::json!({ "status": "archived", "template_key": a.template_key }))
                }
                other => Err(OfficeDispatchError::Validation(format!(
                    "unknown manage_template action: {other}; must be 'create', 'update', or 'archive'"
                ))),
            }
        }

        other => Err(OfficeDispatchError::UnknownCapability(other.to_string())),
    }
}

// ---- 内部 wire 类型（反序列化用·不向外暴露）----

#[derive(serde::Deserialize)]
struct PrincipalRefWire {
    principal_id: String,
    principal_type: String,
}
