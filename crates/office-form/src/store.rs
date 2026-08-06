//! 内置 PG `form` schema 持久化（表单 / 字段库 / 提交 / 填写链接 / 低代码数据模型·记录 / 自动化）。
//!
//! 全部用 `sqlx::query` / `sqlx::query_as` 运行时检查，**禁 `query!` 编译期宏**
//! （对齐 office-approval / office-ledger 风格·`cargo build` 不依赖 DB 连接）。
//!
//! 提交时走 [`crate::engine::validate_submission`] 真校验后才落库（EOS 直接存裸 JSON 的增强）。

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::engine::{self, ValidationError};
use crate::model::{
    AutomationAction, AutomationRule, AutomationRun, AutomationTrigger, DataModel, DataRecord,
    FieldDef, FieldLibraryEntry, FillLink, FillLinkStatus, FormSubmission, FormTemplate, ModelError,
    PrincipalRef, RuleStatus, RunStatus, SubmissionStatus, TriggerType,
};

/// 表单库专用 PG schema 名（与 office/fapiao/gating/approval/memory 隔离）。
pub const FORM_SCHEMA: &str = "form";

/// 表单库错误。
#[derive(Debug, Error)]
pub enum FormStoreError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("model error: {0}")]
    Model(#[from] ModelError),
    #[error("validation: {0}")]
    Validation(String),
    #[error("field validation: {0}")]
    FieldValidation(#[from] ValidationError),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("fill link not usable: {0}")]
    LinkUnusable(String),
}

/// 表单库 store（持有内置 PG 池 + 单租户组织号常量）。
#[derive(Clone)]
pub struct FormStore {
    pool: PgPool,
    organization_id: String,
}

impl FormStore {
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

    /// 幂等建 form schema + 表（首启自建·空库零数据）。
    pub async fn ensure_schema(&self) -> Result<(), FormStoreError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {FORM_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        // 表单模板（fields 结构化为 JSONB Vec<FieldDef>）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {FORM_SCHEMA}.templates (
                template_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                name TEXT NOT NULL,
                fields JSONB NOT NULL DEFAULT '[]'::jsonb,
                created_by_principal_id TEXT NOT NULL,
                created_by_principal_type TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        // 字段库（org 内 field_key 唯一）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {FORM_SCHEMA}.field_library (
                entry_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                field_key TEXT NOT NULL,
                field JSONB NOT NULL,
                created_by_principal_id TEXT NOT NULL,
                created_by_principal_type TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (organization_id, field_key)
            )"
        ))
        .execute(&self.pool)
        .await?;
        // 表单提交（form_data 已过校验引擎）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {FORM_SCHEMA}.submissions (
                submission_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                template_id TEXT NOT NULL REFERENCES {FORM_SCHEMA}.templates(template_id) ON DELETE CASCADE,
                submitted_by_principal_id TEXT NOT NULL,
                submitted_by_principal_type TEXT NOT NULL,
                form_data JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                status TEXT NOT NULL DEFAULT 'submitted',
                via_link_token TEXT,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_{FORM_SCHEMA}_submissions_template
             ON {FORM_SCHEMA}.submissions (organization_id, template_id, created_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        // 填写链接（token 全局唯一·可分享外部匿名填写）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {FORM_SCHEMA}.fill_links (
                link_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                template_id TEXT NOT NULL REFERENCES {FORM_SCHEMA}.templates(template_id) ON DELETE CASCADE,
                token TEXT NOT NULL UNIQUE,
                status TEXT NOT NULL DEFAULT 'active',
                expires_at TIMESTAMPTZ,
                created_by_principal_id TEXT NOT NULL,
                created_by_principal_type TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        // 低代码数据模型（fields 复用表单字段·views 原样存）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {FORM_SCHEMA}.data_models (
                model_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                name TEXT NOT NULL,
                fields JSONB NOT NULL DEFAULT '[]'::jsonb,
                views JSONB NOT NULL DEFAULT '[]'::jsonb,
                created_by_principal_id TEXT NOT NULL,
                created_by_principal_type TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (organization_id, name)
            )"
        ))
        .execute(&self.pool)
        .await?;
        // 低代码数据记录（数据模型一行·data 已过模型字段校验）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {FORM_SCHEMA}.data_records (
                record_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                model_id TEXT NOT NULL REFERENCES {FORM_SCHEMA}.data_models(model_id) ON DELETE CASCADE,
                data JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                created_by_principal_id TEXT NOT NULL,
                created_by_principal_type TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_{FORM_SCHEMA}_data_records_model
             ON {FORM_SCHEMA}.data_records (organization_id, model_id, created_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        // 自动化规则（trigger / action 结构化 JSON·org 内 name 唯一）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {FORM_SCHEMA}.automation_rules (
                rule_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                name TEXT NOT NULL,
                trigger_config JSONB NOT NULL,
                action_config JSONB NOT NULL,
                status TEXT NOT NULL DEFAULT 'active',
                created_by_principal_id TEXT NOT NULL,
                created_by_principal_type TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (organization_id, name)
            )"
        ))
        .execute(&self.pool)
        .await?;
        // 自动化运行（幂等·骨架状态机·动作执行结果留桩）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {FORM_SCHEMA}.automation_runs (
                run_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                rule_id TEXT NOT NULL REFERENCES {FORM_SCHEMA}.automation_rules(rule_id) ON DELETE CASCADE,
                idempotency_key TEXT NOT NULL,
                trigger_payload JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                status TEXT NOT NULL DEFAULT 'queued',
                result_payload JSONB,
                error_code TEXT,
                requested_by_principal_id TEXT NOT NULL,
                requested_by_principal_type TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                completed_at TIMESTAMPTZ,
                UNIQUE (organization_id, rule_id, idempotency_key)
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_{FORM_SCHEMA}_automation_runs_rule
             ON {FORM_SCHEMA}.automation_runs (organization_id, rule_id, status, created_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // ---------------- 表单模板 ----------------

    /// 建表单模板。
    pub async fn create_template(
        &self,
        name: &str,
        fields: Vec<FieldDef>,
        created_by: &PrincipalRef,
    ) -> Result<FormTemplate, FormStoreError> {
        if name.trim().is_empty() {
            return Err(FormStoreError::Validation("template name empty".into()));
        }
        let now = Utc::now();
        let template_id = format!("form-tpl-{}", Uuid::new_v4());
        let fields_json = serde_json::to_value(&fields)?;
        sqlx::query(&format!(
            "INSERT INTO {FORM_SCHEMA}.templates
                (template_id, organization_id, name, fields,
                 created_by_principal_id, created_by_principal_type, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$7)"
        ))
        .bind(&template_id)
        .bind(&self.organization_id)
        .bind(name)
        .bind(&fields_json)
        .bind(&created_by.principal_id)
        .bind(&created_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(FormTemplate {
            template_id,
            organization_id: self.organization_id.clone(),
            name: name.to_string(),
            fields,
            created_by: created_by.clone(),
            created_at: now,
            updated_at: now,
        })
    }

    /// 读表单模板。
    pub async fn get_template(&self, template_id: &str) -> Result<FormTemplate, FormStoreError> {
        let row: Option<TemplateRow> = sqlx::query_as(&format!(
            "SELECT template_id, organization_id, name, fields,
                    created_by_principal_id, created_by_principal_type, created_at, updated_at
             FROM {FORM_SCHEMA}.templates
             WHERE template_id = $1 AND organization_id = $2"
        ))
        .bind(template_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| FormStoreError::NotFound(template_id.to_string()))?
            .into_domain()
    }

    /// 更新模板字段集 / 名称。
    pub async fn update_template(
        &self,
        template_id: &str,
        name: &str,
        fields: Vec<FieldDef>,
    ) -> Result<FormTemplate, FormStoreError> {
        let fields_json = serde_json::to_value(&fields)?;
        let affected = sqlx::query(&format!(
            "UPDATE {FORM_SCHEMA}.templates
             SET name = $1, fields = $2, updated_at = $3
             WHERE template_id = $4 AND organization_id = $5"
        ))
        .bind(name)
        .bind(&fields_json)
        .bind(Utc::now())
        .bind(template_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if affected == 0 {
            return Err(FormStoreError::NotFound(template_id.to_string()));
        }
        self.get_template(template_id).await
    }

    /// 列模板（倒序·limit）。
    pub async fn list_templates(&self, limit: i64) -> Result<Vec<FormTemplate>, FormStoreError> {
        let rows: Vec<TemplateRow> = sqlx::query_as(&format!(
            "SELECT template_id, organization_id, name, fields,
                    created_by_principal_id, created_by_principal_type, created_at, updated_at
             FROM {FORM_SCHEMA}.templates
             WHERE organization_id = $1
             ORDER BY created_at DESC LIMIT $2"
        ))
        .bind(&self.organization_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(TemplateRow::into_domain).collect()
    }

    // ---------------- 字段库 ----------------

    /// upsert 一条字段库条目（org 内 field_key 唯一·重塑 EOS upsert 语义）。
    pub async fn upsert_field(
        &self,
        field: FieldDef,
        created_by: &PrincipalRef,
    ) -> Result<FieldLibraryEntry, FormStoreError> {
        if field.field_key.trim().is_empty() {
            return Err(FormStoreError::Validation("field_key empty".into()));
        }
        let now = Utc::now();
        let entry_id = format!("form-fld-{}", Uuid::new_v4());
        let field_json = serde_json::to_value(&field)?;
        sqlx::query(&format!(
            "INSERT INTO {FORM_SCHEMA}.field_library
                (entry_id, organization_id, field_key, field,
                 created_by_principal_id, created_by_principal_type, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$7)
             ON CONFLICT (organization_id, field_key) DO UPDATE
               SET field = EXCLUDED.field, updated_at = EXCLUDED.updated_at"
        ))
        .bind(&entry_id)
        .bind(&self.organization_id)
        .bind(&field.field_key)
        .bind(&field_json)
        .bind(&created_by.principal_id)
        .bind(&created_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_field(&field.field_key).await
    }

    /// 按 field_key 读字段库条目。
    pub async fn get_field(&self, field_key: &str) -> Result<FieldLibraryEntry, FormStoreError> {
        let row: Option<FieldRow> = sqlx::query_as(&format!(
            "SELECT entry_id, organization_id, field_key, field,
                    created_by_principal_id, created_by_principal_type, created_at, updated_at
             FROM {FORM_SCHEMA}.field_library
             WHERE organization_id = $1 AND field_key = $2"
        ))
        .bind(&self.organization_id)
        .bind(field_key)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| FormStoreError::NotFound(field_key.to_string()))?
            .into_domain()
    }

    /// 列字段库。
    pub async fn list_fields(&self) -> Result<Vec<FieldLibraryEntry>, FormStoreError> {
        let rows: Vec<FieldRow> = sqlx::query_as(&format!(
            "SELECT entry_id, organization_id, field_key, field,
                    created_by_principal_id, created_by_principal_type, created_at, updated_at
             FROM {FORM_SCHEMA}.field_library
             WHERE organization_id = $1 ORDER BY field_key ASC"
        ))
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(FieldRow::into_domain).collect()
    }

    // ---------------- 表单提交（带校验） ----------------

    /// 内部填写提交：按模板字段**真校验** → 通过才落库。
    pub async fn submit(
        &self,
        template_id: &str,
        submitted_by: &PrincipalRef,
        form_data: serde_json::Value,
    ) -> Result<FormSubmission, FormStoreError> {
        self.submit_inner(template_id, submitted_by, form_data, None)
            .await
    }

    /// 经填写链接提交（匿名 / 外部）：先校链接可用 → 再走字段校验。
    pub async fn submit_via_link(
        &self,
        token: &str,
        submitted_by: &PrincipalRef,
        form_data: serde_json::Value,
    ) -> Result<FormSubmission, FormStoreError> {
        let link = self.get_fill_link_by_token(token).await?;
        if !link.is_usable(Utc::now()) {
            return Err(FormStoreError::LinkUnusable(token.to_string()));
        }
        self.submit_inner(&link.template_id, submitted_by, form_data, Some(token.to_string()))
            .await
    }

    async fn submit_inner(
        &self,
        template_id: &str,
        submitted_by: &PrincipalRef,
        form_data: serde_json::Value,
        via_link_token: Option<String>,
    ) -> Result<FormSubmission, FormStoreError> {
        let template = self.get_template(template_id).await?;
        // 真校验：必填 / 类型 / 长度 / 范围 / 正则 / 选项（EOS 不做·本 crate 增强）。
        engine::validate_submission(&template.fields, &form_data, false)?;
        let now = Utc::now();
        let submission_id = format!("form-sub-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {FORM_SCHEMA}.submissions
                (submission_id, organization_id, template_id,
                 submitted_by_principal_id, submitted_by_principal_type,
                 form_data, status, via_link_token, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,'submitted',$7,$8,$8)"
        ))
        .bind(&submission_id)
        .bind(&self.organization_id)
        .bind(template_id)
        .bind(&submitted_by.principal_id)
        .bind(&submitted_by.principal_type)
        .bind(&form_data)
        .bind(&via_link_token)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(FormSubmission {
            submission_id,
            organization_id: self.organization_id.clone(),
            template_id: template_id.to_string(),
            submitted_by: submitted_by.clone(),
            form_data,
            status: SubmissionStatus::Submitted,
            via_link_token,
            created_at: now,
            updated_at: now,
        })
    }

    /// 改提交状态（submitted→processed / voided）。
    pub async fn set_submission_status(
        &self,
        submission_id: &str,
        status: SubmissionStatus,
    ) -> Result<(), FormStoreError> {
        let affected = sqlx::query(&format!(
            "UPDATE {FORM_SCHEMA}.submissions SET status = $1, updated_at = $2
             WHERE submission_id = $3 AND organization_id = $4"
        ))
        .bind(status.as_str())
        .bind(Utc::now())
        .bind(submission_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if affected == 0 {
            return Err(FormStoreError::NotFound(submission_id.to_string()));
        }
        Ok(())
    }

    /// 列某模板的提交（倒序·limit）。
    pub async fn list_submissions(
        &self,
        template_id: &str,
        limit: i64,
    ) -> Result<Vec<FormSubmission>, FormStoreError> {
        let rows: Vec<SubmissionRow> = sqlx::query_as(&format!(
            "SELECT submission_id, organization_id, template_id,
                    submitted_by_principal_id, submitted_by_principal_type,
                    form_data, status, via_link_token, created_at, updated_at
             FROM {FORM_SCHEMA}.submissions
             WHERE organization_id = $1 AND template_id = $2
             ORDER BY created_at DESC LIMIT $3"
        ))
        .bind(&self.organization_id)
        .bind(template_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(SubmissionRow::into_domain).collect()
    }

    // ---------------- 填写链接 ----------------

    /// 建填写链接（token 随机·可选过期）。
    pub async fn create_fill_link(
        &self,
        template_id: &str,
        expires_at: Option<DateTime<Utc>>,
        created_by: &PrincipalRef,
    ) -> Result<FillLink, FormStoreError> {
        // 校模板存在（防悬挂链接）。
        self.get_template(template_id).await?;
        let now = Utc::now();
        let link_id = format!("form-lnk-{}", Uuid::new_v4());
        let token = Uuid::new_v4().simple().to_string();
        sqlx::query(&format!(
            "INSERT INTO {FORM_SCHEMA}.fill_links
                (link_id, organization_id, template_id, token, status, expires_at,
                 created_by_principal_id, created_by_principal_type, created_at, updated_at)
             VALUES ($1,$2,$3,$4,'active',$5,$6,$7,$8,$8)"
        ))
        .bind(&link_id)
        .bind(&self.organization_id)
        .bind(template_id)
        .bind(&token)
        .bind(expires_at)
        .bind(&created_by.principal_id)
        .bind(&created_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(FillLink {
            link_id,
            organization_id: self.organization_id.clone(),
            template_id: template_id.to_string(),
            token,
            status: FillLinkStatus::Active,
            expires_at,
            created_by: created_by.clone(),
            created_at: now,
            updated_at: now,
        })
    }

    /// 按 token 读链接（含跨实例 token 全局唯一·此处仍限 org 防越权读）。
    pub async fn get_fill_link_by_token(&self, token: &str) -> Result<FillLink, FormStoreError> {
        let row: Option<FillLinkRow> = sqlx::query_as(&format!(
            "SELECT link_id, organization_id, template_id, token, status, expires_at,
                    created_by_principal_id, created_by_principal_type, created_at, updated_at
             FROM {FORM_SCHEMA}.fill_links
             WHERE token = $1 AND organization_id = $2"
        ))
        .bind(token)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| FormStoreError::NotFound(token.to_string()))?
            .into_domain()
    }

    /// 停用链接。
    pub async fn disable_fill_link(&self, link_id: &str) -> Result<(), FormStoreError> {
        let affected = sqlx::query(&format!(
            "UPDATE {FORM_SCHEMA}.fill_links SET status = 'disabled', updated_at = $1
             WHERE link_id = $2 AND organization_id = $3"
        ))
        .bind(Utc::now())
        .bind(link_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if affected == 0 {
            return Err(FormStoreError::NotFound(link_id.to_string()));
        }
        Ok(())
    }

    // ---------------- 低代码数据模型 / 记录 ----------------

    /// 建数据模型（name org 内唯一·fields 复用表单字段定义）。
    pub async fn create_data_model(
        &self,
        name: &str,
        fields: Vec<FieldDef>,
        views: serde_json::Value,
        created_by: &PrincipalRef,
    ) -> Result<DataModel, FormStoreError> {
        if name.trim().is_empty() {
            return Err(FormStoreError::Validation("model name empty".into()));
        }
        let now = Utc::now();
        let model_id = format!("form-mdl-{}", Uuid::new_v4());
        let fields_json = serde_json::to_value(&fields)?;
        sqlx::query(&format!(
            "INSERT INTO {FORM_SCHEMA}.data_models
                (model_id, organization_id, name, fields, views,
                 created_by_principal_id, created_by_principal_type, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$8)"
        ))
        .bind(&model_id)
        .bind(&self.organization_id)
        .bind(name)
        .bind(&fields_json)
        .bind(&views)
        .bind(&created_by.principal_id)
        .bind(&created_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(DataModel {
            model_id,
            organization_id: self.organization_id.clone(),
            name: name.to_string(),
            fields,
            views,
            created_by: created_by.clone(),
            created_at: now,
            updated_at: now,
        })
    }

    /// 读数据模型。
    pub async fn get_data_model(&self, model_id: &str) -> Result<DataModel, FormStoreError> {
        let row: Option<DataModelRow> = sqlx::query_as(&format!(
            "SELECT model_id, organization_id, name, fields, views,
                    created_by_principal_id, created_by_principal_type, created_at, updated_at
             FROM {FORM_SCHEMA}.data_models
             WHERE model_id = $1 AND organization_id = $2"
        ))
        .bind(model_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| FormStoreError::NotFound(model_id.to_string()))?
            .into_domain()
    }

    /// 写一条数据记录（按模型字段**真校验** → 通过才落库·数据驱动）。
    pub async fn create_record(
        &self,
        model_id: &str,
        data: serde_json::Value,
        created_by: &PrincipalRef,
    ) -> Result<DataRecord, FormStoreError> {
        let model = self.get_data_model(model_id).await?;
        engine::validate_submission(&model.fields, &data, false)?;
        let now = Utc::now();
        let record_id = format!("form-rec-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {FORM_SCHEMA}.data_records
                (record_id, organization_id, model_id, data,
                 created_by_principal_id, created_by_principal_type, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$7)"
        ))
        .bind(&record_id)
        .bind(&self.organization_id)
        .bind(model_id)
        .bind(&data)
        .bind(&created_by.principal_id)
        .bind(&created_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(DataRecord {
            record_id,
            organization_id: self.organization_id.clone(),
            model_id: model_id.to_string(),
            data,
            created_by: created_by.clone(),
            created_at: now,
            updated_at: now,
        })
    }

    /// 列某模型的记录（倒序·limit）。
    pub async fn list_records(
        &self,
        model_id: &str,
        limit: i64,
    ) -> Result<Vec<DataRecord>, FormStoreError> {
        let rows: Vec<DataRecordRow> = sqlx::query_as(&format!(
            "SELECT record_id, organization_id, model_id, data,
                    created_by_principal_id, created_by_principal_type, created_at, updated_at
             FROM {FORM_SCHEMA}.data_records
             WHERE organization_id = $1 AND model_id = $2
             ORDER BY created_at DESC LIMIT $3"
        ))
        .bind(&self.organization_id)
        .bind(model_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(DataRecordRow::into_domain).collect())
    }

    // ---------------- 自动化规则 / 运行 ----------------

    /// 建自动化规则（name org 内唯一）。
    pub async fn create_rule(
        &self,
        name: &str,
        trigger: AutomationTrigger,
        action: AutomationAction,
        created_by: &PrincipalRef,
    ) -> Result<AutomationRule, FormStoreError> {
        if name.trim().is_empty() {
            return Err(FormStoreError::Validation("rule name empty".into()));
        }
        let now = Utc::now();
        let rule_id = format!("form-rule-{}", Uuid::new_v4());
        let trig_json = serde_json::to_value(&trigger)?;
        let act_json = serde_json::to_value(&action)?;
        sqlx::query(&format!(
            "INSERT INTO {FORM_SCHEMA}.automation_rules
                (rule_id, organization_id, name, trigger_config, action_config, status,
                 created_by_principal_id, created_by_principal_type, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,'active',$6,$7,$8,$8)"
        ))
        .bind(&rule_id)
        .bind(&self.organization_id)
        .bind(name)
        .bind(&trig_json)
        .bind(&act_json)
        .bind(&created_by.principal_id)
        .bind(&created_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(AutomationRule {
            rule_id,
            organization_id: self.organization_id.clone(),
            name: name.to_string(),
            trigger,
            action,
            status: RuleStatus::Active,
            created_by: created_by.clone(),
            created_at: now,
            updated_at: now,
        })
    }

    /// 设规则状态（active / disabled）。
    pub async fn set_rule_status(
        &self,
        rule_id: &str,
        status: RuleStatus,
    ) -> Result<(), FormStoreError> {
        let affected = sqlx::query(&format!(
            "UPDATE {FORM_SCHEMA}.automation_rules SET status = $1, updated_at = $2
             WHERE rule_id = $3 AND organization_id = $4"
        ))
        .bind(status.as_str())
        .bind(Utc::now())
        .bind(rule_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if affected == 0 {
            return Err(FormStoreError::NotFound(rule_id.to_string()));
        }
        Ok(())
    }

    /// 列 active 规则（用于事件分发时筛选命中·骨架）。
    pub async fn list_active_rules(&self) -> Result<Vec<AutomationRule>, FormStoreError> {
        let rows: Vec<RuleRow> = sqlx::query_as(&format!(
            "SELECT rule_id, organization_id, name, trigger_config, action_config, status,
                    created_by_principal_id, created_by_principal_type, created_at, updated_at
             FROM {FORM_SCHEMA}.automation_rules
             WHERE organization_id = $1 AND status = 'active'
             ORDER BY created_at DESC"
        ))
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(RuleRow::into_domain).collect()
    }

    /// 按 rule_id 读规则（编排层执行 run 时取 action）。
    pub async fn get_rule(&self, rule_id: &str) -> Result<AutomationRule, FormStoreError> {
        let row: Option<RuleRow> = sqlx::query_as(&format!(
            "SELECT rule_id, organization_id, name, trigger_config, action_config, status,
                    created_by_principal_id, created_by_principal_type, created_at, updated_at
             FROM {FORM_SCHEMA}.automation_rules
             WHERE rule_id = $1 AND organization_id = $2"
        ))
        .bind(rule_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| FormStoreError::NotFound(rule_id.to_string()))?
            .into_domain()
    }

    /// 派发一个事件：扫 active 规则·命中者 enqueue 一条 run（幂等键去重）。
    ///
    /// 入队后由 office-suite-api 编排层 [`execute_automation_runs`] 真正执行动作
    /// （StartApproval / Notify / CreateRecord / Webhook）。
    /// 返回被入队的 run 列表。
    pub async fn dispatch_event(
        &self,
        event_type: TriggerType,
        event_source_id: &str,
        payload: serde_json::Value,
        idempotency_key: &str,
        requested_by: &PrincipalRef,
    ) -> Result<Vec<AutomationRun>, FormStoreError> {
        let rules = self.list_active_rules().await?;
        let mut enqueued = Vec::new();
        for rule in rules {
            if rule
                .trigger
                .matches(event_type, event_source_id, &payload)
            {
                if let Some(run) = self
                    .enqueue_run(&rule.rule_id, idempotency_key, &payload, requested_by)
                    .await?
                {
                    enqueued.push(run);
                }
            }
        }
        Ok(enqueued)
    }

    /// 入队一条 run（幂等·同 rule 同 key 已存在则返回 None 不重复入队）。
    pub async fn enqueue_run(
        &self,
        rule_id: &str,
        idempotency_key: &str,
        trigger_payload: &serde_json::Value,
        requested_by: &PrincipalRef,
    ) -> Result<Option<AutomationRun>, FormStoreError> {
        let now = Utc::now();
        let run_id = format!("form-run-{}", Uuid::new_v4());
        let affected = sqlx::query(&format!(
            "INSERT INTO {FORM_SCHEMA}.automation_runs
                (run_id, organization_id, rule_id, idempotency_key, trigger_payload, status,
                 requested_by_principal_id, requested_by_principal_type, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,'queued',$6,$7,$8,$8)
             ON CONFLICT (organization_id, rule_id, idempotency_key) DO NOTHING"
        ))
        .bind(&run_id)
        .bind(&self.organization_id)
        .bind(rule_id)
        .bind(idempotency_key)
        .bind(trigger_payload)
        .bind(&requested_by.principal_id)
        .bind(&requested_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if affected == 0 {
            // 幂等命中（已存在）·返回 None。
            return Ok(None);
        }
        Ok(Some(AutomationRun {
            run_id,
            organization_id: self.organization_id.clone(),
            rule_id: rule_id.to_string(),
            idempotency_key: idempotency_key.to_string(),
            trigger_payload: trigger_payload.clone(),
            status: RunStatus::Queued,
            result_payload: None,
            error_code: None,
            requested_by: requested_by.clone(),
            created_at: now,
            updated_at: now,
            completed_at: None,
        }))
    }

    /// 标记 run 开始执行（queued→running·状态机校验）。
    pub async fn start_run(&self, run_id: &str) -> Result<(), FormStoreError> {
        self.transition_run(run_id, RunStatus::Running, None, None)
            .await
    }

    /// 标记 run 成功（running→succeeded·写结果·骨架·实际副作用由编排层完成后回调）。
    pub async fn complete_run(
        &self,
        run_id: &str,
        result: serde_json::Value,
    ) -> Result<(), FormStoreError> {
        self.transition_run(run_id, RunStatus::Succeeded, Some(result), None)
            .await
    }

    /// 标记 run 失败（→failed·写 error_code）。
    pub async fn fail_run(&self, run_id: &str, error_code: &str) -> Result<(), FormStoreError> {
        self.transition_run(run_id, RunStatus::Failed, None, Some(error_code.to_string()))
            .await
    }

    async fn transition_run(
        &self,
        run_id: &str,
        to: RunStatus,
        result: Option<serde_json::Value>,
        error_code: Option<String>,
    ) -> Result<(), FormStoreError> {
        let run = self.get_run(run_id).await?;
        if !run.status.can_transition_to(to) {
            return Err(FormStoreError::Validation(format!(
                "illegal run transition {} -> {}",
                run.status.as_str(),
                to.as_str()
            )));
        }
        let now = Utc::now();
        let completed_at = if to.is_terminal() { Some(now) } else { None };
        sqlx::query(&format!(
            "UPDATE {FORM_SCHEMA}.automation_runs
             SET status = $1, result_payload = COALESCE($2, result_payload),
                 error_code = COALESCE($3, error_code), updated_at = $4, completed_at = $5
             WHERE run_id = $6 AND organization_id = $7"
        ))
        .bind(to.as_str())
        .bind(&result)
        .bind(&error_code)
        .bind(now)
        .bind(completed_at)
        .bind(run_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 读一条 run。
    pub async fn get_run(&self, run_id: &str) -> Result<AutomationRun, FormStoreError> {
        let row: Option<RunRow> = sqlx::query_as(&format!(
            "SELECT run_id, organization_id, rule_id, idempotency_key, trigger_payload, status,
                    result_payload, error_code, requested_by_principal_id, requested_by_principal_type,
                    created_at, updated_at, completed_at
             FROM {FORM_SCHEMA}.automation_runs
             WHERE run_id = $1 AND organization_id = $2"
        ))
        .bind(run_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| FormStoreError::NotFound(run_id.to_string()))?
            .into_domain()
    }

    /// 列某规则的 run（倒序·limit）。
    pub async fn list_runs(
        &self,
        rule_id: &str,
        limit: i64,
    ) -> Result<Vec<AutomationRun>, FormStoreError> {
        let rows: Vec<RunRow> = sqlx::query_as(&format!(
            "SELECT run_id, organization_id, rule_id, idempotency_key, trigger_payload, status,
                    result_payload, error_code, requested_by_principal_id, requested_by_principal_type,
                    created_at, updated_at, completed_at
             FROM {FORM_SCHEMA}.automation_runs
             WHERE organization_id = $1 AND rule_id = $2
             ORDER BY created_at DESC LIMIT $3"
        ))
        .bind(&self.organization_id)
        .bind(rule_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(RunRow::into_domain).collect()
    }
}

// ---------------- sqlx 行映射 ----------------

#[derive(sqlx::FromRow)]
struct TemplateRow {
    template_id: String,
    organization_id: String,
    name: String,
    fields: serde_json::Value,
    created_by_principal_id: String,
    created_by_principal_type: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl TemplateRow {
    fn into_domain(self) -> Result<FormTemplate, FormStoreError> {
        let fields: Vec<FieldDef> = serde_json::from_value(self.fields)?;
        Ok(FormTemplate {
            template_id: self.template_id,
            organization_id: self.organization_id,
            name: self.name,
            fields,
            created_by: PrincipalRef::new(self.created_by_principal_id, self.created_by_principal_type),
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct FieldRow {
    entry_id: String,
    organization_id: String,
    field_key: String,
    field: serde_json::Value,
    created_by_principal_id: String,
    created_by_principal_type: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl FieldRow {
    fn into_domain(self) -> Result<FieldLibraryEntry, FormStoreError> {
        let field: FieldDef = serde_json::from_value(self.field)?;
        Ok(FieldLibraryEntry {
            entry_id: self.entry_id,
            organization_id: self.organization_id,
            field_key: self.field_key,
            field,
            created_by: PrincipalRef::new(self.created_by_principal_id, self.created_by_principal_type),
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct SubmissionRow {
    submission_id: String,
    organization_id: String,
    template_id: String,
    submitted_by_principal_id: String,
    submitted_by_principal_type: String,
    form_data: serde_json::Value,
    status: String,
    via_link_token: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl SubmissionRow {
    fn into_domain(self) -> Result<FormSubmission, FormStoreError> {
        Ok(FormSubmission {
            submission_id: self.submission_id,
            organization_id: self.organization_id,
            template_id: self.template_id,
            submitted_by: PrincipalRef::new(
                self.submitted_by_principal_id,
                self.submitted_by_principal_type,
            ),
            form_data: self.form_data,
            status: SubmissionStatus::parse(&self.status)?,
            via_link_token: self.via_link_token,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct FillLinkRow {
    link_id: String,
    organization_id: String,
    template_id: String,
    token: String,
    status: String,
    expires_at: Option<DateTime<Utc>>,
    created_by_principal_id: String,
    created_by_principal_type: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl FillLinkRow {
    fn into_domain(self) -> Result<FillLink, FormStoreError> {
        Ok(FillLink {
            link_id: self.link_id,
            organization_id: self.organization_id,
            template_id: self.template_id,
            token: self.token,
            status: FillLinkStatus::parse(&self.status)?,
            expires_at: self.expires_at,
            created_by: PrincipalRef::new(self.created_by_principal_id, self.created_by_principal_type),
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct DataModelRow {
    model_id: String,
    organization_id: String,
    name: String,
    fields: serde_json::Value,
    views: serde_json::Value,
    created_by_principal_id: String,
    created_by_principal_type: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl DataModelRow {
    fn into_domain(self) -> Result<DataModel, FormStoreError> {
        let fields: Vec<FieldDef> = serde_json::from_value(self.fields)?;
        Ok(DataModel {
            model_id: self.model_id,
            organization_id: self.organization_id,
            name: self.name,
            fields,
            views: self.views,
            created_by: PrincipalRef::new(self.created_by_principal_id, self.created_by_principal_type),
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct DataRecordRow {
    record_id: String,
    organization_id: String,
    model_id: String,
    data: serde_json::Value,
    created_by_principal_id: String,
    created_by_principal_type: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl DataRecordRow {
    fn into_domain(self) -> DataRecord {
        DataRecord {
            record_id: self.record_id,
            organization_id: self.organization_id,
            model_id: self.model_id,
            data: self.data,
            created_by: PrincipalRef::new(self.created_by_principal_id, self.created_by_principal_type),
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

#[derive(sqlx::FromRow)]
struct RuleRow {
    rule_id: String,
    organization_id: String,
    name: String,
    trigger_config: serde_json::Value,
    action_config: serde_json::Value,
    status: String,
    created_by_principal_id: String,
    created_by_principal_type: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl RuleRow {
    fn into_domain(self) -> Result<AutomationRule, FormStoreError> {
        let trigger: AutomationTrigger = serde_json::from_value(self.trigger_config)?;
        let action: AutomationAction = serde_json::from_value(self.action_config)?;
        Ok(AutomationRule {
            rule_id: self.rule_id,
            organization_id: self.organization_id,
            name: self.name,
            trigger,
            action,
            status: RuleStatus::parse(&self.status)?,
            created_by: PrincipalRef::new(self.created_by_principal_id, self.created_by_principal_type),
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct RunRow {
    run_id: String,
    organization_id: String,
    rule_id: String,
    idempotency_key: String,
    trigger_payload: serde_json::Value,
    status: String,
    result_payload: Option<serde_json::Value>,
    error_code: Option<String>,
    requested_by_principal_id: String,
    requested_by_principal_type: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    completed_at: Option<DateTime<Utc>>,
}

impl RunRow {
    fn into_domain(self) -> Result<AutomationRun, FormStoreError> {
        Ok(AutomationRun {
            run_id: self.run_id,
            organization_id: self.organization_id,
            rule_id: self.rule_id,
            idempotency_key: self.idempotency_key,
            trigger_payload: self.trigger_payload,
            status: RunStatus::parse(&self.status)?,
            result_payload: self.result_payload,
            error_code: self.error_code,
            requested_by: PrincipalRef::new(
                self.requested_by_principal_id,
                self.requested_by_principal_type,
            ),
            created_at: self.created_at,
            updated_at: self.updated_at,
            completed_at: self.completed_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ControlType, FieldRules};
    use sqlx::postgres::PgPoolOptions;

    /// 集成测试：FORM_DATABASE_URL 未设时 graceful skip（宇 Linux 真测）。
    #[tokio::test]
    async fn integration_full_flow() {
        let url = match std::env::var("FORM_DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_full_flow] FORM_DATABASE_URL not set — skipping");
                return;
            }
        };
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .expect("connect");
        let store = FormStore::with_organization(pool, "org-test");
        store.ensure_schema().await.expect("ensure_schema");
        store.ensure_schema().await.expect("idempotent");

        let admin = PrincipalRef::person("admin");

        // 模板：name(必填文本) + amount(0..1000 数值)
        let fields = vec![
            FieldDef {
                field_key: "name".into(),
                label: "姓名".into(),
                control_type: ControlType::Text,
                rules: FieldRules {
                    required: true,
                    ..Default::default()
                },
            },
            FieldDef {
                field_key: "amount".into(),
                label: "金额".into(),
                control_type: ControlType::Number,
                rules: FieldRules {
                    min: Some(0.0),
                    max: Some(1000.0),
                    ..Default::default()
                },
            },
        ];
        let tpl = store
            .create_template("报销单", fields, &admin)
            .await
            .expect("create_template");

        // 非法提交（缺 name + amount 越界）被拦
        let err = store
            .submit(&tpl.template_id, &admin, serde_json::json!({"amount": 5000}))
            .await
            .unwrap_err();
        assert!(matches!(err, FormStoreError::FieldValidation(_)));

        // 合法提交
        let sub = store
            .submit(
                &tpl.template_id,
                &admin,
                serde_json::json!({"name": "alice", "amount": 100}),
            )
            .await
            .expect("submit");
        assert_eq!(sub.status, SubmissionStatus::Submitted);
        assert_eq!(store.list_submissions(&tpl.template_id, 10).await.unwrap().len(), 1);

        // 填写链接 + 经链接提交
        let link = store
            .create_fill_link(&tpl.template_id, None, &admin)
            .await
            .expect("link");
        store
            .submit_via_link(&link.token, &PrincipalRef::person("guest"), serde_json::json!({"name": "bob"}))
            .await
            .expect("submit via link");
        store.disable_fill_link(&link.link_id).await.expect("disable");
        let err = store
            .submit_via_link(&link.token, &admin, serde_json::json!({"name": "x"}))
            .await
            .unwrap_err();
        assert!(matches!(err, FormStoreError::LinkUnusable(_)));

        // 低代码数据模型 + 记录
        let model = store
            .create_data_model(
                "客户",
                vec![FieldDef::text("company", "公司", true)],
                serde_json::json!([]),
                &admin,
            )
            .await
            .expect("model");
        store
            .create_record(&model.model_id, serde_json::json!({"company": "ACME"}), &admin)
            .await
            .expect("record");
        assert_eq!(store.list_records(&model.model_id, 10).await.unwrap().len(), 1);

        // 自动化规则：表单提交且 amount 存在 → 发起审批
        let rule = store
            .create_rule(
                "大额报销转审批",
                AutomationTrigger {
                    trigger_type: TriggerType::FormSubmitted,
                    source_id: Some(tpl.template_id.clone()),
                    conditions: vec![crate::model::FieldCondition::Exists {
                        field: "amount".into(),
                    }],
                },
                AutomationAction::StartApproval {
                    template_key: "expense".into(),
                },
                &admin,
            )
            .await
            .expect("rule");

        // 派发命中事件 → 入队 run
        let enqueued = store
            .dispatch_event(
                TriggerType::FormSubmitted,
                &tpl.template_id,
                serde_json::json!({"amount": 100}),
                "evt-1",
                &admin,
            )
            .await
            .expect("dispatch");
        assert_eq!(enqueued.len(), 1);
        let run_id = enqueued[0].run_id.clone();

        // 幂等：同 key 再派发不重复入队
        let again = store
            .dispatch_event(
                TriggerType::FormSubmitted,
                &tpl.template_id,
                serde_json::json!({"amount": 100}),
                "evt-1",
                &admin,
            )
            .await
            .expect("dispatch again");
        assert_eq!(again.len(), 0);

        // run 生命周期：queued→running→succeeded
        store.start_run(&run_id).await.expect("start");
        store
            .complete_run(&run_id, serde_json::json!({"approval_id": "appr-x"}))
            .await
            .expect("complete");
        let run = store.get_run(&run_id).await.unwrap();
        assert_eq!(run.status, RunStatus::Succeeded);
        assert!(run.completed_at.is_some());

        // 非法转移被拦（succeeded 不能再 running）
        assert!(store.start_run(&run_id).await.is_err());

        // 不命中事件（条件不满足）不入队
        let none = store
            .dispatch_event(
                TriggerType::FormSubmitted,
                &tpl.template_id,
                serde_json::json!({"other": 1}),
                "evt-2",
                &admin,
            )
            .await
            .expect("dispatch no match");
        assert_eq!(none.len(), 0);
        let _ = rule;
    }
}
