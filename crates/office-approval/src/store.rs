//! 内置 PG `approval` schema 持久化（CRUD + 状态事件留痕 + 评论 + 证据）。
//!
//! 全部用 `sqlx::query` / `sqlx::query_as` 运行时检查，**禁 `query!` 编译期宏**
//! （对齐 office-ledger / pg_embedded 风格·`cargo build` 不依赖 DB 连接）。
//!
//! store 把 [`crate::engine`] 算出的纯状态结果**事务化落库**：每次决策 / 转审 / 加签 / 撤回
//! 在一个事务里写实例 + 步骤行 + 一条状态事件留痕（`approval_status_events`·重塑自 EOS 审计语义）。

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::engine::{
    self, ApprovalEngineError, NewApprovalInput, StepDecision, StepOutcome,
};
use crate::model::{
    ApprovalComment, ApprovalEvidence, ApprovalInstance, ApprovalStatus, ApprovalStep,
    ApprovalStepStatus, ApprovalTemplate, ApprovalTemplateStatus, ModelError, PrincipalRef,
    SignMode, TemplateStepSpec,
};

/// 审批库专用 PG schema 名（与 office/fapiao/gating/memory 隔离）。
pub const APPROVAL_SCHEMA: &str = "approval";

/// 审批库错误。
#[derive(Debug, Error)]
pub enum ApprovalStoreError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("model error: {0}")]
    Model(#[from] ModelError),
    #[error("engine error: {0}")]
    Engine(#[from] ApprovalEngineError),
    #[error("validation: {0}")]
    Validation(String),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
}

/// 审批库 store（持有内置 PG 池 + 实例上下文·单租户组织号常量）。
#[derive(Clone)]
pub struct ApprovalStore {
    pool: PgPool,
    organization_id: String,
}

impl ApprovalStore {
    /// 用现成内置 PG 池 + 实例上下文构造（单租户·组织号取自 InstanceContext）。
    pub fn new(pool: PgPool, ctx: &InstanceContext) -> Self {
        Self {
            pool,
            organization_id: ctx.organization_id().to_string(),
        }
    }

    /// 用现成池 + 显式组织号构造（测试 / 无 ctx 场景）。
    pub fn with_organization(pool: PgPool, organization_id: impl Into<String>) -> Self {
        Self {
            pool,
            organization_id: organization_id.into(),
        }
    }

    /// 幂等建 approval schema + 表（与 migrations/0001 一致·首启自建·空库零数据）。
    pub async fn ensure_schema(&self) -> Result<(), ApprovalStoreError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {APPROVAL_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        // 审批模板（含版本号·steps JSON 存 Vec<TemplateStepSpec>）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {APPROVAL_SCHEMA}.templates (
                template_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                template_key TEXT NOT NULL,
                template_version INTEGER NOT NULL DEFAULT 1,
                name TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'active',
                steps JSONB NOT NULL,
                form_schema JSONB,
                created_by_principal_id TEXT NOT NULL,
                created_by_principal_type TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                archived_at TIMESTAMPTZ,
                UNIQUE (organization_id, template_key)
            )"
        ))
        .execute(&self.pool)
        .await?;
        // 审批实例。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {APPROVAL_SCHEMA}.instances (
                approval_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                title TEXT NOT NULL,
                template_id TEXT NOT NULL,
                template_key TEXT NOT NULL,
                template_version INTEGER NOT NULL,
                status TEXT NOT NULL DEFAULT 'pending',
                applicant_principal_id TEXT NOT NULL,
                applicant_principal_type TEXT NOT NULL,
                current_step_index INTEGER NOT NULL DEFAULT 0,
                total_steps INTEGER NOT NULL,
                form_data JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                template_snapshot JSONB NOT NULL,
                form_schema_snapshot JSONB,
                decision_comment TEXT,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                decided_at TIMESTAMPTZ
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_{APPROVAL_SCHEMA}_instances_org_status
             ON {APPROVAL_SCHEMA}.instances (organization_id, status, created_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        // 审批步骤行（会签/或签同 step_index 多行·sign_mode 标本步模式）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {APPROVAL_SCHEMA}.steps (
                step_id TEXT PRIMARY KEY,
                approval_id TEXT NOT NULL REFERENCES {APPROVAL_SCHEMA}.instances(approval_id) ON DELETE CASCADE,
                organization_id TEXT NOT NULL,
                step_index INTEGER NOT NULL,
                sign_mode TEXT NOT NULL DEFAULT 'sequential',
                approver_principal_id TEXT NOT NULL,
                approver_principal_type TEXT NOT NULL,
                status TEXT NOT NULL,
                comment TEXT,
                acted_at TIMESTAMPTZ,
                created_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_{APPROVAL_SCHEMA}_steps_approval_index
             ON {APPROVAL_SCHEMA}.steps (approval_id, step_index)"
        ))
        .execute(&self.pool)
        .await?;
        // 状态事件留痕（每次决策/转审/加签/撤回/催办写一条·重塑 EOS 审计语义）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {APPROVAL_SCHEMA}.status_events (
                event_id TEXT PRIMARY KEY,
                approval_id TEXT NOT NULL REFERENCES {APPROVAL_SCHEMA}.instances(approval_id) ON DELETE CASCADE,
                organization_id TEXT NOT NULL,
                event_kind TEXT NOT NULL,
                from_status TEXT,
                to_status TEXT,
                actor_principal_id TEXT NOT NULL,
                actor_principal_type TEXT NOT NULL,
                note TEXT,
                created_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        // 评论（重塑 EOS migration 0048）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {APPROVAL_SCHEMA}.comments (
                comment_id TEXT PRIMARY KEY,
                approval_id TEXT NOT NULL REFERENCES {APPROVAL_SCHEMA}.instances(approval_id) ON DELETE CASCADE,
                organization_id TEXT NOT NULL,
                body TEXT NOT NULL,
                evidence_refs JSONB NOT NULL DEFAULT '[]'::jsonb,
                author_principal_id TEXT NOT NULL,
                author_principal_type TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        // 证据（重塑 EOS migration 0048·带 checksum）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {APPROVAL_SCHEMA}.evidence (
                evidence_id TEXT PRIMARY KEY,
                approval_id TEXT NOT NULL REFERENCES {APPROVAL_SCHEMA}.instances(approval_id) ON DELETE CASCADE,
                organization_id TEXT NOT NULL,
                evidence_type TEXT NOT NULL,
                title TEXT NOT NULL,
                uri TEXT NOT NULL,
                checksum TEXT,
                metadata JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                submitted_by_principal_id TEXT NOT NULL,
                submitted_by_principal_type TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // ---------------- 模板 ----------------

    /// 创建审批模板（template_key 同实例内唯一·初版本号 1）。
    pub async fn create_template(
        &self,
        template_key: &str,
        name: &str,
        steps: Vec<TemplateStepSpec>,
        form_schema: Option<serde_json::Value>,
        created_by: &PrincipalRef,
    ) -> Result<ApprovalTemplate, ApprovalStoreError> {
        if template_key.trim().is_empty() {
            return Err(ApprovalStoreError::Validation(
                "template_key must not be empty".into(),
            ));
        }
        if steps.is_empty() {
            return Err(ApprovalStoreError::Validation(
                "template must have at least one step".into(),
            ));
        }
        let now = Utc::now();
        let template_id = format!("tpl-{}", Uuid::new_v4());
        let steps_json = serde_json::to_value(&steps)?;
        sqlx::query(&format!(
            "INSERT INTO {APPROVAL_SCHEMA}.templates
                (template_id, organization_id, template_key, template_version, name, status,
                 steps, form_schema, created_by_principal_id, created_by_principal_type,
                 created_at, updated_at)
             VALUES ($1,$2,$3,1,$4,'active',$5,$6,$7,$8,$9,$9)"
        ))
        .bind(&template_id)
        .bind(&self.organization_id)
        .bind(template_key)
        .bind(name)
        .bind(&steps_json)
        .bind(&form_schema)
        .bind(&created_by.principal_id)
        .bind(&created_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(ApprovalTemplate {
            template_id,
            organization_id: self.organization_id.clone(),
            template_key: template_key.to_string(),
            template_version: 1,
            name: name.to_string(),
            status: ApprovalTemplateStatus::Active,
            steps,
            form_schema,
            created_by: created_by.clone(),
            created_at: now,
            updated_at: now,
            archived_at: None,
        })
    }

    /// 按 template_key 取当前模板（组织内）。
    pub async fn get_template(
        &self,
        template_key: &str,
    ) -> Result<ApprovalTemplate, ApprovalStoreError> {
        let row: Option<TemplateRow> = sqlx::query_as(&format!(
            "SELECT template_id, organization_id, template_key, template_version, name, status,
                    steps, form_schema, created_by_principal_id, created_by_principal_type,
                    created_at, updated_at, archived_at
             FROM {APPROVAL_SCHEMA}.templates
             WHERE organization_id = $1 AND template_key = $2"
        ))
        .bind(&self.organization_id)
        .bind(template_key)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| ApprovalStoreError::NotFound(template_key.to_string()))?
            .into_domain()
    }

    /// 更新模板（版本号递增·重塑 EOS 0014/0015 版本语义·在途实例引用快照不受影响）。
    pub async fn update_template(
        &self,
        template_key: &str,
        name: &str,
        steps: Vec<TemplateStepSpec>,
        form_schema: Option<serde_json::Value>,
    ) -> Result<ApprovalTemplate, ApprovalStoreError> {
        if steps.is_empty() {
            return Err(ApprovalStoreError::Validation(
                "template must have at least one step".into(),
            ));
        }
        let current = self.get_template(template_key).await?;
        let next_version = current.template_version + 1;
        let now = Utc::now();
        let steps_json = serde_json::to_value(&steps)?;
        sqlx::query(&format!(
            "UPDATE {APPROVAL_SCHEMA}.templates
             SET name = $1, steps = $2, form_schema = $3, template_version = $4,
                 status = 'active', archived_at = NULL, updated_at = $5
             WHERE organization_id = $6 AND template_key = $7"
        ))
        .bind(name)
        .bind(&steps_json)
        .bind(&form_schema)
        .bind(next_version)
        .bind(now)
        .bind(&self.organization_id)
        .bind(template_key)
        .execute(&self.pool)
        .await?;
        self.get_template(template_key).await
    }

    /// 归档模板（软删·status=archived·新发起会被引擎拦）。
    pub async fn archive_template(&self, template_key: &str) -> Result<(), ApprovalStoreError> {
        let now = Utc::now();
        let affected = sqlx::query(&format!(
            "UPDATE {APPROVAL_SCHEMA}.templates
             SET status = 'archived', archived_at = $1, updated_at = $1
             WHERE organization_id = $2 AND template_key = $3"
        ))
        .bind(now)
        .bind(&self.organization_id)
        .bind(template_key)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if affected == 0 {
            return Err(ApprovalStoreError::NotFound(template_key.to_string()));
        }
        Ok(())
    }

    /// 列出全部模板（组织内·按 created_at 倒序）。
    pub async fn list_templates(
        &self,
        only_active: bool,
    ) -> Result<Vec<ApprovalTemplate>, ApprovalStoreError> {
        let rows: Vec<TemplateRow> = if only_active {
            sqlx::query_as(&format!(
                "SELECT template_id, organization_id, template_key, template_version, name, status,
                        steps, form_schema, created_by_principal_id, created_by_principal_type,
                        created_at, updated_at, archived_at
                 FROM {APPROVAL_SCHEMA}.templates
                 WHERE organization_id = $1 AND status = 'active'
                 ORDER BY created_at DESC"
            ))
            .bind(&self.organization_id)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query_as(&format!(
                "SELECT template_id, organization_id, template_key, template_version, name, status,
                        steps, form_schema, created_by_principal_id, created_by_principal_type,
                        created_at, updated_at, archived_at
                 FROM {APPROVAL_SCHEMA}.templates
                 WHERE organization_id = $1
                 ORDER BY created_at DESC"
            ))
            .bind(&self.organization_id)
            .fetch_all(&self.pool)
            .await?
        };
        rows.into_iter().map(TemplateRow::into_domain).collect()
    }

    // ---------------- 实例发起 ----------------

    /// 按模板发起审批（引擎构链 → 事务写实例 + 步骤 + submitted 事件）。
    pub async fn create_approval(
        &self,
        template_key: &str,
        input: NewApprovalInput,
    ) -> Result<ApprovalInstance, ApprovalStoreError> {
        let template = self.get_template(template_key).await?;
        let (instance, steps) = engine::build_chain(&template, input)?;
        let now = instance.created_at;
        let mut tx = self.pool.begin().await?;
        self.insert_instance_tx(&mut tx, &instance).await?;
        for step in &steps {
            self.insert_step_tx(&mut tx, step).await?;
        }
        self.insert_event_tx(
            &mut tx,
            &instance.approval_id,
            "submitted",
            None,
            Some(ApprovalStatus::Pending),
            &instance.applicant,
            None,
            now,
        )
        .await?;
        tx.commit().await?;
        Ok(instance)
    }

    /// 读一条审批实例。
    pub async fn get_approval(
        &self,
        approval_id: &str,
    ) -> Result<ApprovalInstance, ApprovalStoreError> {
        let row: Option<InstanceRow> = sqlx::query_as(&format!(
            "SELECT approval_id, organization_id, title, template_id, template_key, template_version,
                    status, applicant_principal_id, applicant_principal_type,
                    current_step_index, total_steps, form_data, template_snapshot,
                    form_schema_snapshot, decision_comment, created_at, updated_at, decided_at
             FROM {APPROVAL_SCHEMA}.instances
             WHERE approval_id = $1 AND organization_id = $2"
        ))
        .bind(approval_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| ApprovalStoreError::NotFound(approval_id.to_string()))?
            .into_domain()
    }

    /// 列某状态审批（组织内·倒序·limit）。
    pub async fn list_approvals(
        &self,
        status: Option<ApprovalStatus>,
        limit: i64,
    ) -> Result<Vec<ApprovalInstance>, ApprovalStoreError> {
        let rows: Vec<InstanceRow> = match status {
            Some(st) => {
                sqlx::query_as(&format!(
                    "SELECT approval_id, organization_id, title, template_id, template_key, template_version,
                            status, applicant_principal_id, applicant_principal_type,
                            current_step_index, total_steps, form_data, template_snapshot,
                            form_schema_snapshot, decision_comment, created_at, updated_at, decided_at
                     FROM {APPROVAL_SCHEMA}.instances
                     WHERE organization_id = $1 AND status = $2
                     ORDER BY created_at DESC LIMIT $3"
                ))
                .bind(&self.organization_id)
                .bind(st.as_str())
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(&format!(
                    "SELECT approval_id, organization_id, title, template_id, template_key, template_version,
                            status, applicant_principal_id, applicant_principal_type,
                            current_step_index, total_steps, form_data, template_snapshot,
                            form_schema_snapshot, decision_comment, created_at, updated_at, decided_at
                     FROM {APPROVAL_SCHEMA}.instances
                     WHERE organization_id = $1
                     ORDER BY created_at DESC LIMIT $2"
                ))
                .bind(&self.organization_id)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.into_iter().map(InstanceRow::into_domain).collect()
    }

    /// 列某审批的全部步骤行（按 step_index 升序·会签/或签多行同序）。
    pub async fn list_steps(
        &self,
        approval_id: &str,
    ) -> Result<Vec<ApprovalStep>, ApprovalStoreError> {
        let rows: Vec<StepRow> = sqlx::query_as(&format!(
            "SELECT step_id, approval_id, organization_id, step_index, sign_mode,
                    approver_principal_id, approver_principal_type, status, comment, acted_at, created_at
             FROM {APPROVAL_SCHEMA}.steps
             WHERE approval_id = $1
             ORDER BY step_index ASC, created_at ASC"
        ))
        .bind(approval_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(StepRow::into_domain).collect()
    }

    // ---------------- 状态机动作 ----------------

    /// 决策（approve / reject）：引擎算新态 → 事务落库 + 事件留痕。
    pub async fn decide(
        &self,
        approval_id: &str,
        actor: &PrincipalRef,
        decision: StepDecision,
        comment: Option<String>,
    ) -> Result<ApprovalInstance, ApprovalStoreError> {
        let instance = self.get_approval(approval_id).await?;
        let steps = self.list_steps(approval_id).await?;
        let from_status = instance.status;
        let outcome =
            engine::apply_decision(&instance, &steps, actor, decision, comment.clone())?;
        let kind = match decision {
            StepDecision::Approve => "decided_approve",
            StepDecision::Reject => "decided_reject",
        };
        self.commit_outcome(outcome, actor, kind, from_status, comment)
            .await
    }

    /// 转审：引擎换审批人 → 事务落库。
    pub async fn transfer(
        &self,
        approval_id: &str,
        actor: &PrincipalRef,
        target: &PrincipalRef,
        comment: Option<String>,
    ) -> Result<ApprovalInstance, ApprovalStoreError> {
        let instance = self.get_approval(approval_id).await?;
        let steps = self.list_steps(approval_id).await?;
        let from_status = instance.status;
        let outcome =
            engine::apply_transfer(&instance, &steps, actor, target, comment.clone())?;
        self.commit_outcome(outcome, actor, "transferred", from_status, comment)
            .await
    }

    /// 加签：引擎插步 + 顺延后续 → 事务落库。
    pub async fn add_sign(
        &self,
        approval_id: &str,
        actor: &PrincipalRef,
        added_approver: &PrincipalRef,
        comment: Option<String>,
    ) -> Result<ApprovalInstance, ApprovalStoreError> {
        let instance = self.get_approval(approval_id).await?;
        let steps = self.list_steps(approval_id).await?;
        let from_status = instance.status;
        let (new_instance, inserted, shifted) =
            engine::apply_add_sign(&instance, &steps, actor, added_approver, comment.clone())?;
        let mut tx = self.pool.begin().await?;
        self.update_instance_tx(&mut tx, &new_instance).await?;
        // 先把后续步骤 step_index 顺延（先挪到临时大值避免唯一冲突非必须·此处无唯一约束直接更新）。
        for s in &shifted {
            self.update_step_index_tx(&mut tx, &s.step_id, s.step_index)
                .await?;
        }
        self.insert_step_tx(&mut tx, &inserted).await?;
        self.insert_event_tx(
            &mut tx,
            approval_id,
            "sign_added",
            Some(from_status),
            Some(new_instance.status),
            actor,
            comment.as_deref(),
            new_instance.updated_at,
        )
        .await?;
        tx.commit().await?;
        Ok(new_instance)
    }

    /// 撤回：引擎置 withdrawn + 取消未决步骤 → 事务落库。
    pub async fn withdraw(
        &self,
        approval_id: &str,
        actor: &PrincipalRef,
        comment: Option<String>,
    ) -> Result<ApprovalInstance, ApprovalStoreError> {
        let instance = self.get_approval(approval_id).await?;
        let steps = self.list_steps(approval_id).await?;
        let from_status = instance.status;
        let outcome = engine::apply_withdraw(&instance, &steps, actor, comment.clone())?;
        self.commit_outcome(outcome, actor, "withdrawn", from_status, comment)
            .await
    }

    /// 催办：只写一条 remind 事件留痕（不改状态·重塑 EOS remind 通知语义·此处不发外部通知）。
    /// 校：实例必须 pending（终态无需催办）。
    pub async fn remind(
        &self,
        approval_id: &str,
        actor: &PrincipalRef,
        note: Option<&str>,
    ) -> Result<ApprovalInstance, ApprovalStoreError> {
        let instance = self.get_approval(approval_id).await?;
        if instance.status != ApprovalStatus::Pending {
            return Err(ApprovalStoreError::Validation(format!(
                "approval is not pending (status={})",
                instance.status.as_str()
            )));
        }
        let now = Utc::now();
        let mut tx = self.pool.begin().await?;
        self.insert_event_tx(
            &mut tx,
            approval_id,
            "reminded",
            Some(instance.status),
            Some(instance.status),
            actor,
            note,
            now,
        )
        .await?;
        tx.commit().await?;
        Ok(instance)
    }

    /// 公共收口：把引擎 outcome（实例 + 受影响步骤行）事务落库 + 写事件。
    async fn commit_outcome(
        &self,
        outcome: StepOutcome,
        actor: &PrincipalRef,
        kind: &str,
        from_status: ApprovalStatus,
        note: Option<String>,
    ) -> Result<ApprovalInstance, ApprovalStoreError> {
        let StepOutcome {
            instance,
            changed_steps,
        } = outcome;
        let mut tx = self.pool.begin().await?;
        self.update_instance_tx(&mut tx, &instance).await?;
        for step in &changed_steps {
            self.update_step_tx(&mut tx, step).await?;
        }
        self.insert_event_tx(
            &mut tx,
            &instance.approval_id,
            kind,
            Some(from_status),
            Some(instance.status),
            actor,
            note.as_deref(),
            instance.updated_at,
        )
        .await?;
        tx.commit().await?;
        Ok(instance)
    }

    // ---------------- 评论 / 证据 ----------------

    /// 加评论（重塑 EOS add_approval_comment）。
    pub async fn add_comment(
        &self,
        approval_id: &str,
        body: &str,
        evidence_refs: Vec<String>,
        author: &PrincipalRef,
    ) -> Result<ApprovalComment, ApprovalStoreError> {
        if body.trim().is_empty() {
            return Err(ApprovalStoreError::Validation("comment body empty".into()));
        }
        let now = Utc::now();
        let comment_id = format!("apprc-{}", Uuid::new_v4());
        let refs_json = serde_json::to_value(&evidence_refs)?;
        sqlx::query(&format!(
            "INSERT INTO {APPROVAL_SCHEMA}.comments
                (comment_id, approval_id, organization_id, body, evidence_refs,
                 author_principal_id, author_principal_type, created_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)"
        ))
        .bind(&comment_id)
        .bind(approval_id)
        .bind(&self.organization_id)
        .bind(body)
        .bind(&refs_json)
        .bind(&author.principal_id)
        .bind(&author.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(ApprovalComment {
            comment_id,
            approval_id: approval_id.to_string(),
            organization_id: self.organization_id.clone(),
            body: body.to_string(),
            evidence_refs,
            author: author.clone(),
            created_at: now,
        })
    }

    /// 列评论（按时间升序）。
    pub async fn list_comments(
        &self,
        approval_id: &str,
    ) -> Result<Vec<ApprovalComment>, ApprovalStoreError> {
        let rows: Vec<CommentRow> = sqlx::query_as(&format!(
            "SELECT comment_id, approval_id, organization_id, body, evidence_refs,
                    author_principal_id, author_principal_type, created_at
             FROM {APPROVAL_SCHEMA}.comments
             WHERE approval_id = $1 AND organization_id = $2
             ORDER BY created_at ASC"
        ))
        .bind(approval_id)
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(CommentRow::into_domain).collect()
    }

    /// 挂证据（重塑 EOS attach_approval_evidence）。
    pub async fn attach_evidence(
        &self,
        approval_id: &str,
        evidence_type: &str,
        title: &str,
        uri: &str,
        checksum: Option<String>,
        metadata: serde_json::Value,
        submitted_by: &PrincipalRef,
    ) -> Result<ApprovalEvidence, ApprovalStoreError> {
        let now = Utc::now();
        let evidence_id = format!("appre-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {APPROVAL_SCHEMA}.evidence
                (evidence_id, approval_id, organization_id, evidence_type, title, uri, checksum,
                 metadata, submitted_by_principal_id, submitted_by_principal_type, created_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"
        ))
        .bind(&evidence_id)
        .bind(approval_id)
        .bind(&self.organization_id)
        .bind(evidence_type)
        .bind(title)
        .bind(uri)
        .bind(&checksum)
        .bind(&metadata)
        .bind(&submitted_by.principal_id)
        .bind(&submitted_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(ApprovalEvidence {
            evidence_id,
            approval_id: approval_id.to_string(),
            organization_id: self.organization_id.clone(),
            evidence_type: evidence_type.to_string(),
            title: title.to_string(),
            uri: uri.to_string(),
            checksum,
            metadata,
            submitted_by: submitted_by.clone(),
            created_at: now,
        })
    }

    /// 列证据（按时间升序）。
    pub async fn list_evidence(
        &self,
        approval_id: &str,
    ) -> Result<Vec<ApprovalEvidence>, ApprovalStoreError> {
        let rows: Vec<EvidenceRow> = sqlx::query_as(&format!(
            "SELECT evidence_id, approval_id, organization_id, evidence_type, title, uri, checksum,
                    metadata, submitted_by_principal_id, submitted_by_principal_type, created_at
             FROM {APPROVAL_SCHEMA}.evidence
             WHERE approval_id = $1 AND organization_id = $2
             ORDER BY created_at ASC"
        ))
        .bind(approval_id)
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(EvidenceRow::into_domain).collect())
    }

    // ---------------- 事务内私有写 ----------------

    async fn insert_instance_tx(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        inst: &ApprovalInstance,
    ) -> Result<(), ApprovalStoreError> {
        sqlx::query(&format!(
            "INSERT INTO {APPROVAL_SCHEMA}.instances
                (approval_id, organization_id, title, template_id, template_key, template_version,
                 status, applicant_principal_id, applicant_principal_type,
                 current_step_index, total_steps, form_data, template_snapshot,
                 form_schema_snapshot, decision_comment, created_at, updated_at, decided_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18)"
        ))
        .bind(&inst.approval_id)
        .bind(&inst.organization_id)
        .bind(&inst.title)
        .bind(&inst.template_id)
        .bind(&inst.template_key)
        .bind(inst.template_version)
        .bind(inst.status.as_str())
        .bind(&inst.applicant.principal_id)
        .bind(&inst.applicant.principal_type)
        .bind(inst.current_step_index as i32)
        .bind(inst.total_steps as i32)
        .bind(&inst.form_data)
        .bind(&inst.template_snapshot)
        .bind(&inst.form_schema_snapshot)
        .bind(&inst.decision_comment)
        .bind(inst.created_at)
        .bind(inst.updated_at)
        .bind(inst.decided_at)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    async fn update_instance_tx(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        inst: &ApprovalInstance,
    ) -> Result<(), ApprovalStoreError> {
        sqlx::query(&format!(
            "UPDATE {APPROVAL_SCHEMA}.instances
             SET status = $1, current_step_index = $2, total_steps = $3,
                 decision_comment = $4, updated_at = $5, decided_at = $6
             WHERE approval_id = $7 AND organization_id = $8"
        ))
        .bind(inst.status.as_str())
        .bind(inst.current_step_index as i32)
        .bind(inst.total_steps as i32)
        .bind(&inst.decision_comment)
        .bind(inst.updated_at)
        .bind(inst.decided_at)
        .bind(&inst.approval_id)
        .bind(&self.organization_id)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    async fn insert_step_tx(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        step: &ApprovalStep,
    ) -> Result<(), ApprovalStoreError> {
        sqlx::query(&format!(
            "INSERT INTO {APPROVAL_SCHEMA}.steps
                (step_id, approval_id, organization_id, step_index, sign_mode,
                 approver_principal_id, approver_principal_type, status, comment, acted_at, created_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"
        ))
        .bind(&step.step_id)
        .bind(&step.approval_id)
        .bind(&step.organization_id)
        .bind(step.step_index as i32)
        .bind(step.sign_mode.as_str())
        .bind(&step.approver.principal_id)
        .bind(&step.approver.principal_type)
        .bind(step.status.as_str())
        .bind(&step.comment)
        .bind(step.acted_at)
        .bind(step.created_at)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    async fn update_step_tx(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        step: &ApprovalStep,
    ) -> Result<(), ApprovalStoreError> {
        sqlx::query(&format!(
            "UPDATE {APPROVAL_SCHEMA}.steps
             SET status = $1, comment = $2, acted_at = $3,
                 approver_principal_id = $4, approver_principal_type = $5, step_index = $6
             WHERE step_id = $7"
        ))
        .bind(step.status.as_str())
        .bind(&step.comment)
        .bind(step.acted_at)
        .bind(&step.approver.principal_id)
        .bind(&step.approver.principal_type)
        .bind(step.step_index as i32)
        .bind(&step.step_id)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    async fn update_step_index_tx(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        step_id: &str,
        step_index: usize,
    ) -> Result<(), ApprovalStoreError> {
        sqlx::query(&format!(
            "UPDATE {APPROVAL_SCHEMA}.steps SET step_index = $1 WHERE step_id = $2"
        ))
        .bind(step_index as i32)
        .bind(step_id)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_event_tx(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        approval_id: &str,
        kind: &str,
        from_status: Option<ApprovalStatus>,
        to_status: Option<ApprovalStatus>,
        actor: &PrincipalRef,
        note: Option<&str>,
        at: DateTime<Utc>,
    ) -> Result<(), ApprovalStoreError> {
        let event_id = format!("appev-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {APPROVAL_SCHEMA}.status_events
                (event_id, approval_id, organization_id, event_kind, from_status, to_status,
                 actor_principal_id, actor_principal_type, note, created_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"
        ))
        .bind(&event_id)
        .bind(approval_id)
        .bind(&self.organization_id)
        .bind(kind)
        .bind(from_status.map(|s| s.as_str()))
        .bind(to_status.map(|s| s.as_str()))
        .bind(&actor.principal_id)
        .bind(&actor.principal_type)
        .bind(note)
        .bind(at)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

// ---------------- sqlx 行映射 ----------------

#[derive(sqlx::FromRow)]
struct TemplateRow {
    template_id: String,
    organization_id: String,
    template_key: String,
    template_version: i32,
    name: String,
    status: String,
    steps: serde_json::Value,
    form_schema: Option<serde_json::Value>,
    created_by_principal_id: String,
    created_by_principal_type: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    archived_at: Option<DateTime<Utc>>,
}

impl TemplateRow {
    fn into_domain(self) -> Result<ApprovalTemplate, ApprovalStoreError> {
        let steps: Vec<TemplateStepSpec> = serde_json::from_value(self.steps)?;
        Ok(ApprovalTemplate {
            template_id: self.template_id,
            organization_id: self.organization_id,
            template_key: self.template_key,
            template_version: self.template_version,
            name: self.name,
            status: ApprovalTemplateStatus::parse(&self.status)?,
            steps,
            form_schema: self.form_schema,
            created_by: PrincipalRef::new(
                self.created_by_principal_id,
                self.created_by_principal_type,
            ),
            created_at: self.created_at,
            updated_at: self.updated_at,
            archived_at: self.archived_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct InstanceRow {
    approval_id: String,
    organization_id: String,
    title: String,
    template_id: String,
    template_key: String,
    template_version: i32,
    status: String,
    applicant_principal_id: String,
    applicant_principal_type: String,
    current_step_index: i32,
    total_steps: i32,
    form_data: serde_json::Value,
    template_snapshot: serde_json::Value,
    form_schema_snapshot: Option<serde_json::Value>,
    decision_comment: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    decided_at: Option<DateTime<Utc>>,
}

impl InstanceRow {
    fn into_domain(self) -> Result<ApprovalInstance, ApprovalStoreError> {
        Ok(ApprovalInstance {
            approval_id: self.approval_id,
            organization_id: self.organization_id,
            title: self.title,
            template_id: self.template_id,
            template_key: self.template_key,
            template_version: self.template_version,
            status: ApprovalStatus::parse(&self.status)?,
            applicant: PrincipalRef::new(
                self.applicant_principal_id,
                self.applicant_principal_type,
            ),
            current_step_index: self.current_step_index.max(0) as usize,
            total_steps: self.total_steps.max(0) as usize,
            form_data: self.form_data,
            template_snapshot: self.template_snapshot,
            form_schema_snapshot: self.form_schema_snapshot,
            decision_comment: self.decision_comment,
            created_at: self.created_at,
            updated_at: self.updated_at,
            decided_at: self.decided_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct StepRow {
    step_id: String,
    approval_id: String,
    organization_id: String,
    step_index: i32,
    sign_mode: String,
    approver_principal_id: String,
    approver_principal_type: String,
    status: String,
    comment: Option<String>,
    acted_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

impl StepRow {
    fn into_domain(self) -> Result<ApprovalStep, ApprovalStoreError> {
        Ok(ApprovalStep {
            step_id: self.step_id,
            approval_id: self.approval_id,
            organization_id: self.organization_id,
            step_index: self.step_index.max(0) as usize,
            sign_mode: SignMode::parse(&self.sign_mode)?,
            approver: PrincipalRef::new(
                self.approver_principal_id,
                self.approver_principal_type,
            ),
            status: ApprovalStepStatus::parse(&self.status)?,
            comment: self.comment,
            acted_at: self.acted_at,
            created_at: self.created_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct CommentRow {
    comment_id: String,
    approval_id: String,
    organization_id: String,
    body: String,
    evidence_refs: serde_json::Value,
    author_principal_id: String,
    author_principal_type: String,
    created_at: DateTime<Utc>,
}

impl CommentRow {
    fn into_domain(self) -> Result<ApprovalComment, ApprovalStoreError> {
        let evidence_refs: Vec<String> = serde_json::from_value(self.evidence_refs)?;
        Ok(ApprovalComment {
            comment_id: self.comment_id,
            approval_id: self.approval_id,
            organization_id: self.organization_id,
            body: self.body,
            evidence_refs,
            author: PrincipalRef::new(self.author_principal_id, self.author_principal_type),
            created_at: self.created_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct EvidenceRow {
    evidence_id: String,
    approval_id: String,
    organization_id: String,
    evidence_type: String,
    title: String,
    uri: String,
    checksum: Option<String>,
    metadata: serde_json::Value,
    submitted_by_principal_id: String,
    submitted_by_principal_type: String,
    created_at: DateTime<Utc>,
}

impl EvidenceRow {
    fn into_domain(self) -> ApprovalEvidence {
        ApprovalEvidence {
            evidence_id: self.evidence_id,
            approval_id: self.approval_id,
            organization_id: self.organization_id,
            evidence_type: self.evidence_type,
            title: self.title,
            uri: self.uri,
            checksum: self.checksum,
            metadata: self.metadata,
            submitted_by: PrincipalRef::new(
                self.submitted_by_principal_id,
                self.submitted_by_principal_type,
            ),
            created_at: self.created_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::postgres::PgPoolOptions;

    /// 集成测试：APPROVAL_DATABASE_URL 未设时 graceful skip（宇 Linux 真测·不标 ignore）。
    #[tokio::test]
    async fn integration_full_flow() {
        let url = match std::env::var("APPROVAL_DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_full_flow] APPROVAL_DATABASE_URL not set — skipping");
                return;
            }
        };
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .expect("connect");
        let store = ApprovalStore::with_organization(pool, "org-test");
        store.ensure_schema().await.expect("ensure_schema");
        store.ensure_schema().await.expect("idempotent");

        // 两步顺签模板：bob → carol
        let steps = vec![
            TemplateStepSpec::sequential(0, PrincipalRef::person("bob")),
            TemplateStepSpec::sequential(1, PrincipalRef::person("carol")),
        ];
        store
            .create_template("expense", "报销审批", steps, None, &PrincipalRef::person("admin"))
            .await
            .expect("create_template");

        let inst = store
            .create_approval(
                "expense",
                NewApprovalInput {
                    title: "报销 100".into(),
                    applicant: PrincipalRef::person("alice"),
                    form_data: serde_json::json!({"amount": 100}),
                },
            )
            .await
            .expect("create_approval");
        assert_eq!(inst.status, ApprovalStatus::Pending);

        // 加评论 + 证据
        store
            .add_comment(&inst.approval_id, "请尽快审批", vec![], &PrincipalRef::person("alice"))
            .await
            .expect("comment");
        store
            .attach_evidence(
                &inst.approval_id,
                "file",
                "发票.pdf",
                "seafile://x",
                Some("abc".into()),
                serde_json::json!({}),
                &PrincipalRef::person("alice"),
            )
            .await
            .expect("evidence");
        assert_eq!(store.list_comments(&inst.approval_id).await.unwrap().len(), 1);
        assert_eq!(store.list_evidence(&inst.approval_id).await.unwrap().len(), 1);

        // 催办
        store
            .remind(&inst.approval_id, &PrincipalRef::person("alice"), Some("快点"))
            .await
            .expect("remind");

        // bob 通过 → 推进 step1
        let after1 = store
            .decide(&inst.approval_id, &PrincipalRef::person("bob"), StepDecision::Approve, Some("ok".into()))
            .await
            .expect("decide bob");
        assert_eq!(after1.status, ApprovalStatus::Pending);
        assert_eq!(after1.current_step_index, 1);

        // 非当前审批人决策被拦
        let err = store
            .decide(&inst.approval_id, &PrincipalRef::person("bob"), StepDecision::Approve, None)
            .await
            .unwrap_err();
        assert!(matches!(err, ApprovalStoreError::Engine(_)));

        // carol 通过 → 整单通过
        let after2 = store
            .decide(&inst.approval_id, &PrincipalRef::person("carol"), StepDecision::Approve, None)
            .await
            .expect("decide carol");
        assert_eq!(after2.status, ApprovalStatus::Approved);
        assert!(after2.decided_at.is_some());
    }
}
