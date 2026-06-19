//! 内置 PG `project` schema 持久化（项目 / 工作项 / 里程碑 / OKR / 绩效 CRUD + 进度聚合写回）。
//!
//! 全部用 `sqlx::query` / `sqlx::query_as` 运行时检查，**禁 `query!` 编译期宏**
//! （对齐 office-approval / office-ledger·`cargo build` 不依赖 DB 连接）。
//!
//! 状态流转走 [`crate::engine`] 校验后落库；进度（项目 / OKR）由引擎重算后写回缓存列。
//! 单租户：`organization_id` 取自 [`InstanceContext`]·所有写入带该常量、所有读不做跨租户过滤
//! （单实例即单组织·过滤只是与 EOS 行为对齐的护栏）。

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::engine::{self, ProjectEngineError};
use crate::model::{
    KeyResult, Kpi, KpiStatus, Milestone, MilestoneStatus, ModelError, Objective, OkrPeriod,
    OneOnOne, OneOnOneStatus, PerfPeriod, PerformanceReview, PrincipalRef, Project, ProjectStatus,
    ReviewStatus, WorkItem, WorkItemPriority, WorkItemStatus, WorkItemType,
};

/// 项目库专用 PG schema 名（与 office/approval/fapiao/gating/memory 隔离）。
pub const PROJECT_SCHEMA: &str = "project";

/// 项目库错误。
#[derive(Debug, Error)]
pub enum ProjectStoreError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("model error: {0}")]
    Model(#[from] ModelError),
    #[error("engine error: {0}")]
    Engine(#[from] ProjectEngineError),
    #[error("validation: {0}")]
    Validation(String),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
}

/// 项目库 store（持有内置 PG 池 + 单租户组织号常量）。
#[derive(Clone)]
pub struct ProjectStore {
    pool: PgPool,
    organization_id: String,
}

impl ProjectStore {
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

    /// 幂等建 project schema + 表（与 migrations/0001 一致·首启自建·空库零数据）。
    pub async fn ensure_schema(&self) -> Result<(), ProjectStoreError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {PROJECT_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        // 项目。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {PROJECT_SCHEMA}.projects (
                project_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                name TEXT NOT NULL,
                description TEXT,
                status TEXT NOT NULL DEFAULT 'planning',
                owner_principal_id TEXT NOT NULL,
                owner_principal_type TEXT NOT NULL,
                start_date DATE,
                end_date DATE,
                progress DOUBLE PRECISION NOT NULL DEFAULT 0.0,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_{PROJECT_SCHEMA}_projects_org_status
             ON {PROJECT_SCHEMA}.projects (organization_id, status, created_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        // 工作项（parent_id 自引用层级）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {PROJECT_SCHEMA}.work_items (
                work_item_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                project_id TEXT NOT NULL REFERENCES {PROJECT_SCHEMA}.projects(project_id) ON DELETE CASCADE,
                item_type TEXT NOT NULL DEFAULT 'task',
                title TEXT NOT NULL,
                description TEXT,
                status TEXT NOT NULL DEFAULT 'backlog',
                priority TEXT NOT NULL DEFAULT 'medium',
                assignee_principal_id TEXT,
                assignee_principal_type TEXT,
                parent_id TEXT REFERENCES {PROJECT_SCHEMA}.work_items(work_item_id) ON DELETE SET NULL,
                due_date DATE,
                tags JSONB NOT NULL DEFAULT '[]'::jsonb,
                created_by_principal_id TEXT NOT NULL,
                created_by_principal_type TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_{PROJECT_SCHEMA}_work_items_project
             ON {PROJECT_SCHEMA}.work_items (project_id, status)"
        ))
        .execute(&self.pool)
        .await?;
        // 里程碑。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {PROJECT_SCHEMA}.milestones (
                milestone_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                project_id TEXT NOT NULL REFERENCES {PROJECT_SCHEMA}.projects(project_id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                description TEXT,
                target_date DATE NOT NULL,
                status TEXT NOT NULL DEFAULT 'planned',
                work_item_ids JSONB NOT NULL DEFAULT '[]'::jsonb,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        // OKR 目标（key_results 存强类型 Vec<KeyResult> JSON·父子对齐 parent_objective_id）。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {PROJECT_SCHEMA}.objectives (
                objective_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                title TEXT NOT NULL,
                owner_principal_id TEXT NOT NULL,
                owner_principal_type TEXT NOT NULL,
                project_id TEXT REFERENCES {PROJECT_SCHEMA}.projects(project_id) ON DELETE SET NULL,
                parent_objective_id TEXT REFERENCES {PROJECT_SCHEMA}.objectives(objective_id) ON DELETE SET NULL,
                period TEXT NOT NULL,
                key_results JSONB NOT NULL DEFAULT '[]'::jsonb,
                progress DOUBLE PRECISION NOT NULL DEFAULT 0.0,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_{PROJECT_SCHEMA}_objectives_period
             ON {PROJECT_SCHEMA}.objectives (organization_id, period)"
        ))
        .execute(&self.pool)
        .await?;
        // 绩效 KPI。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {PROJECT_SCHEMA}.kpis (
                kpi_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                period TEXT NOT NULL,
                employee_principal_id TEXT NOT NULL,
                employee_principal_type TEXT NOT NULL,
                manager_principal_id TEXT NOT NULL,
                manager_principal_type TEXT NOT NULL,
                title TEXT NOT NULL,
                metric_key TEXT NOT NULL,
                target_value DOUBLE PRECISION NOT NULL,
                current_value DOUBLE PRECISION NOT NULL DEFAULT 0.0,
                unit TEXT,
                weight DOUBLE PRECISION NOT NULL DEFAULT 1.0,
                status TEXT NOT NULL DEFAULT 'active',
                source_objective_id TEXT REFERENCES {PROJECT_SCHEMA}.objectives(objective_id) ON DELETE SET NULL,
                created_by_principal_id TEXT NOT NULL,
                created_by_principal_type TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_{PROJECT_SCHEMA}_kpis_employee
             ON {PROJECT_SCHEMA}.kpis (organization_id, period, employee_principal_id, employee_principal_type, status)"
        ))
        .execute(&self.pool)
        .await?;
        // 绩效评审。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {PROJECT_SCHEMA}.reviews (
                review_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                period TEXT NOT NULL,
                employee_principal_id TEXT NOT NULL,
                employee_principal_type TEXT NOT NULL,
                manager_principal_id TEXT NOT NULL,
                manager_principal_type TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'draft',
                overall_score DOUBLE PRECISION,
                summary TEXT,
                strengths JSONB NOT NULL DEFAULT '[]'::jsonb,
                improvements JSONB NOT NULL DEFAULT '[]'::jsonb,
                kpi_ids JSONB NOT NULL DEFAULT '[]'::jsonb,
                objective_ids JSONB NOT NULL DEFAULT '[]'::jsonb,
                created_by_principal_id TEXT NOT NULL,
                created_by_principal_type TEXT NOT NULL,
                completed_at TIMESTAMPTZ,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_{PROJECT_SCHEMA}_reviews_employee
             ON {PROJECT_SCHEMA}.reviews (organization_id, period, employee_principal_id, employee_principal_type, status)"
        ))
        .execute(&self.pool)
        .await?;
        // 1on1 谈话。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {PROJECT_SCHEMA}.one_on_ones (
                one_on_one_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                period TEXT NOT NULL,
                employee_principal_id TEXT NOT NULL,
                employee_principal_type TEXT NOT NULL,
                manager_principal_id TEXT NOT NULL,
                manager_principal_type TEXT NOT NULL,
                scheduled_for DATE NOT NULL,
                status TEXT NOT NULL DEFAULT 'scheduled',
                agenda JSONB NOT NULL DEFAULT '[]'::jsonb,
                notes TEXT,
                action_items JSONB NOT NULL DEFAULT '[]'::jsonb,
                created_by_principal_id TEXT NOT NULL,
                created_by_principal_type TEXT NOT NULL,
                completed_at TIMESTAMPTZ,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // ======================== 项目 ========================

    /// 创建项目（初始 planning·进度 0）。
    pub async fn create_project(
        &self,
        name: &str,
        description: Option<&str>,
        owner: &PrincipalRef,
        start_date: Option<NaiveDate>,
        end_date: Option<NaiveDate>,
    ) -> Result<Project, ProjectStoreError> {
        if name.trim().is_empty() {
            return Err(ProjectStoreError::Validation("name must not be empty".into()));
        }
        let now = Utc::now();
        let project_id = format!("proj-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {PROJECT_SCHEMA}.projects
                (project_id, organization_id, name, description, status,
                 owner_principal_id, owner_principal_type, start_date, end_date,
                 progress, created_at, updated_at)
             VALUES ($1,$2,$3,$4,'planning',$5,$6,$7,$8,0.0,$9,$9)"
        ))
        .bind(&project_id)
        .bind(&self.organization_id)
        .bind(name)
        .bind(description)
        .bind(&owner.principal_id)
        .bind(&owner.principal_type)
        .bind(start_date)
        .bind(end_date)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_project(&project_id).await
    }

    /// 取项目。
    pub async fn get_project(&self, project_id: &str) -> Result<Project, ProjectStoreError> {
        let row: Option<ProjectRow> = sqlx::query_as(&format!(
            "SELECT project_id, organization_id, name, description, status,
                    owner_principal_id, owner_principal_type, start_date, end_date,
                    progress, created_at, updated_at
             FROM {PROJECT_SCHEMA}.projects
             WHERE organization_id = $1 AND project_id = $2"
        ))
        .bind(&self.organization_id)
        .bind(project_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| ProjectStoreError::NotFound(project_id.to_string()))?
            .into_domain()
    }

    /// 列出项目（组织内·按创建倒序·可按状态过滤）。
    pub async fn list_projects(
        &self,
        status: Option<ProjectStatus>,
    ) -> Result<Vec<Project>, ProjectStoreError> {
        let rows: Vec<ProjectRow> = match status {
            Some(s) => {
                sqlx::query_as(&format!(
                    "SELECT project_id, organization_id, name, description, status,
                            owner_principal_id, owner_principal_type, start_date, end_date,
                            progress, created_at, updated_at
                     FROM {PROJECT_SCHEMA}.projects
                     WHERE organization_id = $1 AND status = $2
                     ORDER BY created_at DESC"
                ))
                .bind(&self.organization_id)
                .bind(s.as_str())
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(&format!(
                    "SELECT project_id, organization_id, name, description, status,
                            owner_principal_id, owner_principal_type, start_date, end_date,
                            progress, created_at, updated_at
                     FROM {PROJECT_SCHEMA}.projects
                     WHERE organization_id = $1
                     ORDER BY created_at DESC"
                ))
                .bind(&self.organization_id)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.into_iter().map(|r| r.into_domain()).collect()
    }

    /// 项目状态流转（引擎校验非法跳变后落库）。
    pub async fn transition_project(
        &self,
        project_id: &str,
        to: ProjectStatus,
    ) -> Result<Project, ProjectStoreError> {
        let cur = self.get_project(project_id).await?;
        let next = engine::transition_project(cur.status, to)?;
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {PROJECT_SCHEMA}.projects SET status = $1, updated_at = $2
             WHERE organization_id = $3 AND project_id = $4"
        ))
        .bind(next.as_str())
        .bind(now)
        .bind(&self.organization_id)
        .bind(project_id)
        .execute(&self.pool)
        .await?;
        self.get_project(project_id).await
    }

    /// 重算并写回项目进度（聚合工作项·见 [`engine::project_progress`]）。返回新进度。
    pub async fn recompute_project_progress(
        &self,
        project_id: &str,
    ) -> Result<f64, ProjectStoreError> {
        let items = self.list_work_items(project_id).await?;
        let progress = engine::project_progress(&items);
        sqlx::query(&format!(
            "UPDATE {PROJECT_SCHEMA}.projects SET progress = $1, updated_at = $2
             WHERE organization_id = $3 AND project_id = $4"
        ))
        .bind(progress)
        .bind(Utc::now())
        .bind(&self.organization_id)
        .bind(project_id)
        .execute(&self.pool)
        .await?;
        Ok(progress)
    }

    // ======================== 工作项 ========================

    /// 创建工作项（默认 backlog）。
    #[allow(clippy::too_many_arguments)]
    pub async fn create_work_item(
        &self,
        project_id: &str,
        item_type: WorkItemType,
        title: &str,
        description: Option<&str>,
        priority: WorkItemPriority,
        assignee: Option<&PrincipalRef>,
        parent_id: Option<&str>,
        due_date: Option<NaiveDate>,
        tags: &[String],
        created_by: &PrincipalRef,
    ) -> Result<WorkItem, ProjectStoreError> {
        if title.trim().is_empty() {
            return Err(ProjectStoreError::Validation("title must not be empty".into()));
        }
        let now = Utc::now();
        let work_item_id = format!("wi-{}", Uuid::new_v4());
        let tags_json = serde_json::to_value(tags)?;
        sqlx::query(&format!(
            "INSERT INTO {PROJECT_SCHEMA}.work_items
                (work_item_id, organization_id, project_id, item_type, title, description,
                 status, priority, assignee_principal_id, assignee_principal_type, parent_id,
                 due_date, tags, created_by_principal_id, created_by_principal_type,
                 created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,'backlog',$7,$8,$9,$10,$11,$12,$13,$14,$15,$15)"
        ))
        .bind(&work_item_id)
        .bind(&self.organization_id)
        .bind(project_id)
        .bind(item_type.as_str())
        .bind(title)
        .bind(description)
        .bind(priority.as_str())
        .bind(assignee.map(|a| a.principal_id.as_str()))
        .bind(assignee.map(|a| a.principal_type.as_str()))
        .bind(parent_id)
        .bind(due_date)
        .bind(&tags_json)
        .bind(&created_by.principal_id)
        .bind(&created_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_work_item(&work_item_id).await
    }

    /// 取工作项。
    pub async fn get_work_item(&self, work_item_id: &str) -> Result<WorkItem, ProjectStoreError> {
        let row: Option<WorkItemRow> = sqlx::query_as(&format!(
            "SELECT work_item_id, organization_id, project_id, item_type, title, description,
                    status, priority, assignee_principal_id, assignee_principal_type, parent_id,
                    due_date, tags, created_by_principal_id, created_by_principal_type,
                    created_at, updated_at
             FROM {PROJECT_SCHEMA}.work_items
             WHERE organization_id = $1 AND work_item_id = $2"
        ))
        .bind(&self.organization_id)
        .bind(work_item_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| ProjectStoreError::NotFound(work_item_id.to_string()))?
            .into_domain()
    }

    /// 列出某项目全部工作项（按创建升序）。
    pub async fn list_work_items(
        &self,
        project_id: &str,
    ) -> Result<Vec<WorkItem>, ProjectStoreError> {
        let rows: Vec<WorkItemRow> = sqlx::query_as(&format!(
            "SELECT work_item_id, organization_id, project_id, item_type, title, description,
                    status, priority, assignee_principal_id, assignee_principal_type, parent_id,
                    due_date, tags, created_by_principal_id, created_by_principal_type,
                    created_at, updated_at
             FROM {PROJECT_SCHEMA}.work_items
             WHERE organization_id = $1 AND project_id = $2
             ORDER BY created_at ASC"
        ))
        .bind(&self.organization_id)
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(|r| r.into_domain()).collect()
    }

    /// 工作项状态流转（引擎校验后落库·随后重算所属项目进度）。
    pub async fn transition_work_item(
        &self,
        work_item_id: &str,
        to: WorkItemStatus,
    ) -> Result<WorkItem, ProjectStoreError> {
        let cur = self.get_work_item(work_item_id).await?;
        let next = engine::transition_work_item(cur.status, to)?;
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {PROJECT_SCHEMA}.work_items SET status = $1, updated_at = $2
             WHERE organization_id = $3 AND work_item_id = $4"
        ))
        .bind(next.as_str())
        .bind(now)
        .bind(&self.organization_id)
        .bind(work_item_id)
        .execute(&self.pool)
        .await?;
        // 工作项状态变 → 重算项目进度（聚合缓存写回）。
        self.recompute_project_progress(&cur.project_id).await?;
        self.get_work_item(work_item_id).await
    }

    // ======================== 里程碑 ========================

    /// 创建里程碑（默认 planned）。
    pub async fn create_milestone(
        &self,
        project_id: &str,
        name: &str,
        description: Option<&str>,
        target_date: NaiveDate,
        work_item_ids: &[String],
    ) -> Result<Milestone, ProjectStoreError> {
        if name.trim().is_empty() {
            return Err(ProjectStoreError::Validation("name must not be empty".into()));
        }
        let now = Utc::now();
        let milestone_id = format!("ms-{}", Uuid::new_v4());
        let ids_json = serde_json::to_value(work_item_ids)?;
        sqlx::query(&format!(
            "INSERT INTO {PROJECT_SCHEMA}.milestones
                (milestone_id, organization_id, project_id, name, description,
                 target_date, status, work_item_ids, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,'planned',$7,$8,$8)"
        ))
        .bind(&milestone_id)
        .bind(&self.organization_id)
        .bind(project_id)
        .bind(name)
        .bind(description)
        .bind(target_date)
        .bind(&ids_json)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_milestone(&milestone_id).await
    }

    /// 取里程碑。
    pub async fn get_milestone(&self, milestone_id: &str) -> Result<Milestone, ProjectStoreError> {
        let row: Option<MilestoneRow> = sqlx::query_as(&format!(
            "SELECT milestone_id, organization_id, project_id, name, description,
                    target_date, status, work_item_ids, created_at, updated_at
             FROM {PROJECT_SCHEMA}.milestones
             WHERE organization_id = $1 AND milestone_id = $2"
        ))
        .bind(&self.organization_id)
        .bind(milestone_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| ProjectStoreError::NotFound(milestone_id.to_string()))?
            .into_domain()
    }

    /// 列出某项目里程碑（按目标日期升序）。
    pub async fn list_milestones(
        &self,
        project_id: &str,
    ) -> Result<Vec<Milestone>, ProjectStoreError> {
        let rows: Vec<MilestoneRow> = sqlx::query_as(&format!(
            "SELECT milestone_id, organization_id, project_id, name, description,
                    target_date, status, work_item_ids, created_at, updated_at
             FROM {PROJECT_SCHEMA}.milestones
             WHERE organization_id = $1 AND project_id = $2
             ORDER BY target_date ASC"
        ))
        .bind(&self.organization_id)
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(|r| r.into_domain()).collect()
    }

    /// 设置里程碑状态（无复杂状态机·直接设·桩：达成判定由调用方按工作项 done 算）。
    pub async fn set_milestone_status(
        &self,
        milestone_id: &str,
        status: MilestoneStatus,
    ) -> Result<Milestone, ProjectStoreError> {
        let affected = sqlx::query(&format!(
            "UPDATE {PROJECT_SCHEMA}.milestones SET status = $1, updated_at = $2
             WHERE organization_id = $3 AND milestone_id = $4"
        ))
        .bind(status.as_str())
        .bind(Utc::now())
        .bind(&self.organization_id)
        .bind(milestone_id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if affected == 0 {
            return Err(ProjectStoreError::NotFound(milestone_id.to_string()));
        }
        self.get_milestone(milestone_id).await
    }

    // ======================== OKR ========================

    /// 创建 OKR 目标（key_results 强类型·进度按引擎算后落库）。
    pub async fn create_objective(
        &self,
        title: &str,
        owner: &PrincipalRef,
        period: &OkrPeriod,
        key_results: Vec<KeyResult>,
        project_id: Option<&str>,
        parent_objective_id: Option<&str>,
    ) -> Result<Objective, ProjectStoreError> {
        if title.trim().is_empty() {
            return Err(ProjectStoreError::Validation("title must not be empty".into()));
        }
        let now = Utc::now();
        let objective_id = format!("obj-{}", Uuid::new_v4());
        let krs_json = serde_json::to_value(&key_results)?;
        // 初始进度由引擎按 KR 当前值算（多数情况起点 0·但允许非 0 起点）。
        let draft = Objective {
            objective_id: objective_id.clone(),
            organization_id: self.organization_id.clone(),
            title: title.to_string(),
            owner: owner.clone(),
            project_id: project_id.map(|s| s.to_string()),
            parent_objective_id: parent_objective_id.map(|s| s.to_string()),
            period: period.clone(),
            key_results,
            progress: 0.0,
            created_at: now,
            updated_at: now,
        };
        let progress = engine::objective_progress(&draft);
        sqlx::query(&format!(
            "INSERT INTO {PROJECT_SCHEMA}.objectives
                (objective_id, organization_id, title, owner_principal_id, owner_principal_type,
                 project_id, parent_objective_id, period, key_results, progress,
                 created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$11)"
        ))
        .bind(&objective_id)
        .bind(&self.organization_id)
        .bind(title)
        .bind(&owner.principal_id)
        .bind(&owner.principal_type)
        .bind(project_id)
        .bind(parent_objective_id)
        .bind(period.as_str())
        .bind(&krs_json)
        .bind(progress)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_objective(&objective_id).await
    }

    /// 取 OKR 目标。
    pub async fn get_objective(&self, objective_id: &str) -> Result<Objective, ProjectStoreError> {
        let row: Option<ObjectiveRow> = sqlx::query_as(&format!(
            "SELECT objective_id, organization_id, title, owner_principal_id, owner_principal_type,
                    project_id, parent_objective_id, period, key_results, progress,
                    created_at, updated_at
             FROM {PROJECT_SCHEMA}.objectives
             WHERE organization_id = $1 AND objective_id = $2"
        ))
        .bind(&self.organization_id)
        .bind(objective_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| ProjectStoreError::NotFound(objective_id.to_string()))?
            .into_domain()
    }

    /// 列出某周期 OKR 目标。
    pub async fn list_objectives(
        &self,
        period: &OkrPeriod,
    ) -> Result<Vec<Objective>, ProjectStoreError> {
        let rows: Vec<ObjectiveRow> = sqlx::query_as(&format!(
            "SELECT objective_id, organization_id, title, owner_principal_id, owner_principal_type,
                    project_id, parent_objective_id, period, key_results, progress,
                    created_at, updated_at
             FROM {PROJECT_SCHEMA}.objectives
             WHERE organization_id = $1 AND period = $2
             ORDER BY created_at ASC"
        ))
        .bind(&self.organization_id)
        .bind(period.as_str())
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(|r| r.into_domain()).collect()
    }

    /// 更新某 KR 的当前值并重算 + 写回目标进度。返回新目标进度。
    pub async fn update_key_result(
        &self,
        objective_id: &str,
        kr_id: &str,
        current_value: f64,
    ) -> Result<f64, ProjectStoreError> {
        let mut obj = self.get_objective(objective_id).await?;
        let kr = obj
            .key_results
            .iter_mut()
            .find(|k| k.kr_id == kr_id)
            .ok_or_else(|| ProjectStoreError::NotFound(format!("kr:{kr_id}")))?;
        kr.current_value = current_value;
        let progress = engine::objective_progress(&obj);
        let krs_json = serde_json::to_value(&obj.key_results)?;
        sqlx::query(&format!(
            "UPDATE {PROJECT_SCHEMA}.objectives
             SET key_results = $1, progress = $2, updated_at = $3
             WHERE organization_id = $4 AND objective_id = $5"
        ))
        .bind(&krs_json)
        .bind(progress)
        .bind(Utc::now())
        .bind(&self.organization_id)
        .bind(objective_id)
        .execute(&self.pool)
        .await?;
        Ok(progress)
    }

    // ======================== 绩效 KPI ========================

    /// 创建 KPI。
    #[allow(clippy::too_many_arguments)]
    pub async fn create_kpi(
        &self,
        period: &PerfPeriod,
        employee: &PrincipalRef,
        manager: &PrincipalRef,
        title: &str,
        metric_key: &str,
        target_value: f64,
        unit: Option<&str>,
        weight: f64,
        source_objective_id: Option<&str>,
        created_by: &PrincipalRef,
    ) -> Result<Kpi, ProjectStoreError> {
        if title.trim().is_empty() {
            return Err(ProjectStoreError::Validation("title must not be empty".into()));
        }
        let now = Utc::now();
        let kpi_id = format!("kpi-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {PROJECT_SCHEMA}.kpis
                (kpi_id, organization_id, period, employee_principal_id, employee_principal_type,
                 manager_principal_id, manager_principal_type, title, metric_key, target_value,
                 current_value, unit, weight, status, source_objective_id,
                 created_by_principal_id, created_by_principal_type, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,0.0,$11,$12,'active',$13,$14,$15,$16,$16)"
        ))
        .bind(&kpi_id)
        .bind(&self.organization_id)
        .bind(period.as_str())
        .bind(&employee.principal_id)
        .bind(&employee.principal_type)
        .bind(&manager.principal_id)
        .bind(&manager.principal_type)
        .bind(title)
        .bind(metric_key)
        .bind(target_value)
        .bind(unit)
        .bind(weight)
        .bind(source_objective_id)
        .bind(&created_by.principal_id)
        .bind(&created_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_kpi(&kpi_id).await
    }

    /// 取 KPI。
    pub async fn get_kpi(&self, kpi_id: &str) -> Result<Kpi, ProjectStoreError> {
        let row: Option<KpiRow> = sqlx::query_as(&format!(
            "SELECT kpi_id, organization_id, period, employee_principal_id, employee_principal_type,
                    manager_principal_id, manager_principal_type, title, metric_key, target_value,
                    current_value, unit, weight, status, source_objective_id,
                    created_by_principal_id, created_by_principal_type, created_at, updated_at
             FROM {PROJECT_SCHEMA}.kpis
             WHERE organization_id = $1 AND kpi_id = $2"
        ))
        .bind(&self.organization_id)
        .bind(kpi_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| ProjectStoreError::NotFound(kpi_id.to_string()))?
            .into_domain()
    }

    /// 列出某员工某周期 KPI。
    pub async fn list_kpis(
        &self,
        period: &PerfPeriod,
        employee: &PrincipalRef,
    ) -> Result<Vec<Kpi>, ProjectStoreError> {
        let rows: Vec<KpiRow> = sqlx::query_as(&format!(
            "SELECT kpi_id, organization_id, period, employee_principal_id, employee_principal_type,
                    manager_principal_id, manager_principal_type, title, metric_key, target_value,
                    current_value, unit, weight, status, source_objective_id,
                    created_by_principal_id, created_by_principal_type, created_at, updated_at
             FROM {PROJECT_SCHEMA}.kpis
             WHERE organization_id = $1 AND period = $2
               AND employee_principal_id = $3 AND employee_principal_type = $4
             ORDER BY created_at ASC"
        ))
        .bind(&self.organization_id)
        .bind(period.as_str())
        .bind(&employee.principal_id)
        .bind(&employee.principal_type)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(|r| r.into_domain()).collect()
    }

    /// 更新 KPI 当前值（推进达成）。
    pub async fn update_kpi_value(
        &self,
        kpi_id: &str,
        current_value: f64,
    ) -> Result<Kpi, ProjectStoreError> {
        let affected = sqlx::query(&format!(
            "UPDATE {PROJECT_SCHEMA}.kpis SET current_value = $1, updated_at = $2
             WHERE organization_id = $3 AND kpi_id = $4"
        ))
        .bind(current_value)
        .bind(Utc::now())
        .bind(&self.organization_id)
        .bind(kpi_id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if affected == 0 {
            return Err(ProjectStoreError::NotFound(kpi_id.to_string()));
        }
        self.get_kpi(kpi_id).await
    }

    /// 设置 KPI 状态（achieved / missed / cancelled）。
    pub async fn set_kpi_status(
        &self,
        kpi_id: &str,
        status: KpiStatus,
    ) -> Result<Kpi, ProjectStoreError> {
        let affected = sqlx::query(&format!(
            "UPDATE {PROJECT_SCHEMA}.kpis SET status = $1, updated_at = $2
             WHERE organization_id = $3 AND kpi_id = $4"
        ))
        .bind(status.as_str())
        .bind(Utc::now())
        .bind(&self.organization_id)
        .bind(kpi_id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if affected == 0 {
            return Err(ProjectStoreError::NotFound(kpi_id.to_string()));
        }
        self.get_kpi(kpi_id).await
    }

    // ======================== 绩效评审 ========================

    /// 发起绩效评审（初始 draft·纳入 KPI / OKR id）。
    #[allow(clippy::too_many_arguments)]
    pub async fn create_review(
        &self,
        period: &PerfPeriod,
        employee: &PrincipalRef,
        manager: &PrincipalRef,
        kpi_ids: &[String],
        objective_ids: &[String],
        created_by: &PrincipalRef,
    ) -> Result<PerformanceReview, ProjectStoreError> {
        let now = Utc::now();
        let review_id = format!("rev-{}", Uuid::new_v4());
        let kpi_json = serde_json::to_value(kpi_ids)?;
        let obj_json = serde_json::to_value(objective_ids)?;
        sqlx::query(&format!(
            "INSERT INTO {PROJECT_SCHEMA}.reviews
                (review_id, organization_id, period, employee_principal_id, employee_principal_type,
                 manager_principal_id, manager_principal_type, status, strengths, improvements,
                 kpi_ids, objective_ids, created_by_principal_id, created_by_principal_type,
                 created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,'draft','[]'::jsonb,'[]'::jsonb,$8,$9,$10,$11,$12,$12)"
        ))
        .bind(&review_id)
        .bind(&self.organization_id)
        .bind(period.as_str())
        .bind(&employee.principal_id)
        .bind(&employee.principal_type)
        .bind(&manager.principal_id)
        .bind(&manager.principal_type)
        .bind(&kpi_json)
        .bind(&obj_json)
        .bind(&created_by.principal_id)
        .bind(&created_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_review(&review_id).await
    }

    /// 取评审。
    pub async fn get_review(&self, review_id: &str) -> Result<PerformanceReview, ProjectStoreError> {
        let row: Option<ReviewRow> = sqlx::query_as(&format!(
            "SELECT review_id, organization_id, period, employee_principal_id, employee_principal_type,
                    manager_principal_id, manager_principal_type, status, overall_score, summary,
                    strengths, improvements, kpi_ids, objective_ids,
                    created_by_principal_id, created_by_principal_type, completed_at,
                    created_at, updated_at
             FROM {PROJECT_SCHEMA}.reviews
             WHERE organization_id = $1 AND review_id = $2"
        ))
        .bind(&self.organization_id)
        .bind(review_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| ProjectStoreError::NotFound(review_id.to_string()))?
            .into_domain()
    }

    /// 评审状态流转（引擎/模型校验·终态写 completed_at）。
    pub async fn transition_review(
        &self,
        review_id: &str,
        to: ReviewStatus,
    ) -> Result<PerformanceReview, ProjectStoreError> {
        let cur = self.get_review(review_id).await?;
        if cur.status == to || !cur.status.can_transition_to(to) {
            return Err(ProjectStoreError::Validation(format!(
                "illegal review transition: {} -> {}",
                cur.status.as_str(),
                to.as_str()
            )));
        }
        let now = Utc::now();
        let completed_at = if to.is_terminal() { Some(now) } else { None };
        sqlx::query(&format!(
            "UPDATE {PROJECT_SCHEMA}.reviews SET status = $1, completed_at = $2, updated_at = $3
             WHERE organization_id = $4 AND review_id = $5"
        ))
        .bind(to.as_str())
        .bind(completed_at)
        .bind(now)
        .bind(&self.organization_id)
        .bind(review_id)
        .execute(&self.pool)
        .await?;
        self.get_review(review_id).await
    }

    /// 写入评审评分内容（综合分 / 总结 / 优劣势·一般在 submitted 时调）。
    pub async fn set_review_content(
        &self,
        review_id: &str,
        overall_score: Option<f64>,
        summary: Option<&str>,
        strengths: &[String],
        improvements: &[String],
    ) -> Result<PerformanceReview, ProjectStoreError> {
        let s_json = serde_json::to_value(strengths)?;
        let i_json = serde_json::to_value(improvements)?;
        let affected = sqlx::query(&format!(
            "UPDATE {PROJECT_SCHEMA}.reviews
             SET overall_score = $1, summary = $2, strengths = $3, improvements = $4, updated_at = $5
             WHERE organization_id = $6 AND review_id = $7"
        ))
        .bind(overall_score)
        .bind(summary)
        .bind(&s_json)
        .bind(&i_json)
        .bind(Utc::now())
        .bind(&self.organization_id)
        .bind(review_id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if affected == 0 {
            return Err(ProjectStoreError::NotFound(review_id.to_string()));
        }
        self.get_review(review_id).await
    }

    // ======================== 1on1 ========================

    /// 安排 1on1（初始 scheduled）。
    pub async fn create_one_on_one(
        &self,
        period: &PerfPeriod,
        employee: &PrincipalRef,
        manager: &PrincipalRef,
        scheduled_for: NaiveDate,
        agenda: &[String],
        created_by: &PrincipalRef,
    ) -> Result<OneOnOne, ProjectStoreError> {
        let now = Utc::now();
        let one_on_one_id = format!("oo-{}", Uuid::new_v4());
        let agenda_json = serde_json::to_value(agenda)?;
        sqlx::query(&format!(
            "INSERT INTO {PROJECT_SCHEMA}.one_on_ones
                (one_on_one_id, organization_id, period, employee_principal_id, employee_principal_type,
                 manager_principal_id, manager_principal_type, scheduled_for, status, agenda,
                 action_items, created_by_principal_id, created_by_principal_type, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,'scheduled',$9,'[]'::jsonb,$10,$11,$12,$12)"
        ))
        .bind(&one_on_one_id)
        .bind(&self.organization_id)
        .bind(period.as_str())
        .bind(&employee.principal_id)
        .bind(&employee.principal_type)
        .bind(&manager.principal_id)
        .bind(&manager.principal_type)
        .bind(scheduled_for)
        .bind(&agenda_json)
        .bind(&created_by.principal_id)
        .bind(&created_by.principal_type)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_one_on_one(&one_on_one_id).await
    }

    /// 取 1on1。
    pub async fn get_one_on_one(&self, id: &str) -> Result<OneOnOne, ProjectStoreError> {
        let row: Option<OneOnOneRow> = sqlx::query_as(&format!(
            "SELECT one_on_one_id, organization_id, period, employee_principal_id, employee_principal_type,
                    manager_principal_id, manager_principal_type, scheduled_for, status, agenda,
                    notes, action_items, created_by_principal_id, created_by_principal_type,
                    completed_at, created_at, updated_at
             FROM {PROJECT_SCHEMA}.one_on_ones
             WHERE organization_id = $1 AND one_on_one_id = $2"
        ))
        .bind(&self.organization_id)
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| ProjectStoreError::NotFound(id.to_string()))?
            .into_domain()
    }

    /// 完成 1on1（写纪要 / 行动项·状态→completed·模型校验）。
    pub async fn complete_one_on_one(
        &self,
        id: &str,
        notes: Option<&str>,
        action_items: &[String],
    ) -> Result<OneOnOne, ProjectStoreError> {
        let cur = self.get_one_on_one(id).await?;
        if !cur.status.can_transition_to(OneOnOneStatus::Completed) {
            return Err(ProjectStoreError::Validation(format!(
                "illegal one_on_one transition: {} -> completed",
                cur.status.as_str()
            )));
        }
        let now = Utc::now();
        let ai_json = serde_json::to_value(action_items)?;
        sqlx::query(&format!(
            "UPDATE {PROJECT_SCHEMA}.one_on_ones
             SET status = 'completed', notes = $1, action_items = $2, completed_at = $3, updated_at = $3
             WHERE organization_id = $4 AND one_on_one_id = $5"
        ))
        .bind(notes)
        .bind(&ai_json)
        .bind(now)
        .bind(&self.organization_id)
        .bind(id)
        .execute(&self.pool)
        .await?;
        self.get_one_on_one(id).await
    }
}

// ---------------- sqlx 行映射 ----------------

/// 把双列 principal（id + type）还原成 Option<PrincipalRef>（任一为 None 视为无）。
fn opt_principal(id: Option<String>, ty: Option<String>) -> Option<PrincipalRef> {
    match (id, ty) {
        (Some(id), Some(ty)) => Some(PrincipalRef::new(id, ty)),
        _ => None,
    }
}

#[derive(sqlx::FromRow)]
struct ProjectRow {
    project_id: String,
    organization_id: String,
    name: String,
    description: Option<String>,
    status: String,
    owner_principal_id: String,
    owner_principal_type: String,
    start_date: Option<NaiveDate>,
    end_date: Option<NaiveDate>,
    progress: f64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl ProjectRow {
    fn into_domain(self) -> Result<Project, ProjectStoreError> {
        Ok(Project {
            project_id: self.project_id,
            organization_id: self.organization_id,
            name: self.name,
            description: self.description,
            status: ProjectStatus::parse(&self.status)?,
            owner: PrincipalRef::new(self.owner_principal_id, self.owner_principal_type),
            start_date: self.start_date,
            end_date: self.end_date,
            progress: self.progress,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct WorkItemRow {
    work_item_id: String,
    organization_id: String,
    project_id: String,
    item_type: String,
    title: String,
    description: Option<String>,
    status: String,
    priority: String,
    assignee_principal_id: Option<String>,
    assignee_principal_type: Option<String>,
    parent_id: Option<String>,
    due_date: Option<NaiveDate>,
    tags: serde_json::Value,
    created_by_principal_id: String,
    created_by_principal_type: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl WorkItemRow {
    fn into_domain(self) -> Result<WorkItem, ProjectStoreError> {
        let tags: Vec<String> = serde_json::from_value(self.tags)?;
        Ok(WorkItem {
            work_item_id: self.work_item_id,
            organization_id: self.organization_id,
            project_id: self.project_id,
            item_type: WorkItemType::parse(&self.item_type)?,
            title: self.title,
            description: self.description,
            status: WorkItemStatus::parse(&self.status)?,
            priority: WorkItemPriority::parse(&self.priority)?,
            assignee: opt_principal(self.assignee_principal_id, self.assignee_principal_type),
            parent_id: self.parent_id,
            due_date: self.due_date,
            tags,
            created_by: PrincipalRef::new(
                self.created_by_principal_id,
                self.created_by_principal_type,
            ),
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct MilestoneRow {
    milestone_id: String,
    organization_id: String,
    project_id: String,
    name: String,
    description: Option<String>,
    target_date: NaiveDate,
    status: String,
    work_item_ids: serde_json::Value,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl MilestoneRow {
    fn into_domain(self) -> Result<Milestone, ProjectStoreError> {
        let work_item_ids: Vec<String> = serde_json::from_value(self.work_item_ids)?;
        Ok(Milestone {
            milestone_id: self.milestone_id,
            organization_id: self.organization_id,
            project_id: self.project_id,
            name: self.name,
            description: self.description,
            target_date: self.target_date,
            status: MilestoneStatus::parse(&self.status)?,
            work_item_ids,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ObjectiveRow {
    objective_id: String,
    organization_id: String,
    title: String,
    owner_principal_id: String,
    owner_principal_type: String,
    project_id: Option<String>,
    parent_objective_id: Option<String>,
    period: String,
    key_results: serde_json::Value,
    progress: f64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl ObjectiveRow {
    fn into_domain(self) -> Result<Objective, ProjectStoreError> {
        let key_results: Vec<KeyResult> = serde_json::from_value(self.key_results)?;
        Ok(Objective {
            objective_id: self.objective_id,
            organization_id: self.organization_id,
            title: self.title,
            owner: PrincipalRef::new(self.owner_principal_id, self.owner_principal_type),
            project_id: self.project_id,
            parent_objective_id: self.parent_objective_id,
            period: OkrPeriod(self.period),
            key_results,
            progress: self.progress,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct KpiRow {
    kpi_id: String,
    organization_id: String,
    period: String,
    employee_principal_id: String,
    employee_principal_type: String,
    manager_principal_id: String,
    manager_principal_type: String,
    title: String,
    metric_key: String,
    target_value: f64,
    current_value: f64,
    unit: Option<String>,
    weight: f64,
    status: String,
    source_objective_id: Option<String>,
    created_by_principal_id: String,
    created_by_principal_type: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl KpiRow {
    fn into_domain(self) -> Result<Kpi, ProjectStoreError> {
        Ok(Kpi {
            kpi_id: self.kpi_id,
            organization_id: self.organization_id,
            period: PerfPeriod(self.period),
            employee: PrincipalRef::new(
                self.employee_principal_id,
                self.employee_principal_type,
            ),
            manager: PrincipalRef::new(self.manager_principal_id, self.manager_principal_type),
            title: self.title,
            metric_key: self.metric_key,
            target_value: self.target_value,
            current_value: self.current_value,
            unit: self.unit,
            weight: self.weight,
            status: KpiStatus::parse(&self.status)?,
            source_objective_id: self.source_objective_id,
            created_by: PrincipalRef::new(
                self.created_by_principal_id,
                self.created_by_principal_type,
            ),
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ReviewRow {
    review_id: String,
    organization_id: String,
    period: String,
    employee_principal_id: String,
    employee_principal_type: String,
    manager_principal_id: String,
    manager_principal_type: String,
    status: String,
    overall_score: Option<f64>,
    summary: Option<String>,
    strengths: serde_json::Value,
    improvements: serde_json::Value,
    kpi_ids: serde_json::Value,
    objective_ids: serde_json::Value,
    created_by_principal_id: String,
    created_by_principal_type: String,
    completed_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl ReviewRow {
    fn into_domain(self) -> Result<PerformanceReview, ProjectStoreError> {
        Ok(PerformanceReview {
            review_id: self.review_id,
            organization_id: self.organization_id,
            period: PerfPeriod(self.period),
            employee: PrincipalRef::new(
                self.employee_principal_id,
                self.employee_principal_type,
            ),
            manager: PrincipalRef::new(self.manager_principal_id, self.manager_principal_type),
            status: ReviewStatus::parse(&self.status)?,
            overall_score: self.overall_score,
            summary: self.summary,
            strengths: serde_json::from_value(self.strengths)?,
            improvements: serde_json::from_value(self.improvements)?,
            kpi_ids: serde_json::from_value(self.kpi_ids)?,
            objective_ids: serde_json::from_value(self.objective_ids)?,
            created_by: PrincipalRef::new(
                self.created_by_principal_id,
                self.created_by_principal_type,
            ),
            completed_at: self.completed_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct OneOnOneRow {
    one_on_one_id: String,
    organization_id: String,
    period: String,
    employee_principal_id: String,
    employee_principal_type: String,
    manager_principal_id: String,
    manager_principal_type: String,
    scheduled_for: NaiveDate,
    status: String,
    agenda: serde_json::Value,
    notes: Option<String>,
    action_items: serde_json::Value,
    created_by_principal_id: String,
    created_by_principal_type: String,
    completed_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl OneOnOneRow {
    fn into_domain(self) -> Result<OneOnOne, ProjectStoreError> {
        Ok(OneOnOne {
            one_on_one_id: self.one_on_one_id,
            organization_id: self.organization_id,
            period: PerfPeriod(self.period),
            employee: PrincipalRef::new(
                self.employee_principal_id,
                self.employee_principal_type,
            ),
            manager: PrincipalRef::new(self.manager_principal_id, self.manager_principal_type),
            scheduled_for: self.scheduled_for,
            status: OneOnOneStatus::parse(&self.status)?,
            agenda: serde_json::from_value(self.agenda)?,
            notes: self.notes,
            action_items: serde_json::from_value(self.action_items)?,
            created_by: PrincipalRef::new(
                self.created_by_principal_id,
                self.created_by_principal_type,
            ),
            completed_at: self.completed_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}
