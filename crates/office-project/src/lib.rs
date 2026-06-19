//! office-project — AgentOS X 办公套件 · 项目 / OKR / 绩效（A-14 重写搬）。
//!
//! 提取源（只读）：EOS control-plane migration `0023_projects`（项目）/ `0028_project_enhanced`
//! （工作项 / 里程碑 / OKR）/ `0083_performance_closure`（KPI / 评审 / 1on1）。EOS 这几域薄、
//! 未生产验证（OKR `key_results` 整存无结构 JSONB、项目 `progress` 列常存 0.0 未真算、
//! OKR 无父子对齐、绩效评审无显式状态机）——**重写为单机单租户第一性设计为主、非照搬**：
//!
//! - EOS 是多租户 SaaS：每表带 `organization_id REFERENCES enterprise_organizations` 外键 +
//!   `WHERE organization_id = $n` 过滤 + space_id 多租户耦合。
//! - AgentOS X 是**单机单租户**：`organization_id` 退化为 [`office_suite_core::InstanceContext`]
//!   实例级常量、删 enterprise_organizations 外键 / space_id 耦合、不做跨租户过滤。
//!
//! # 模块
//! - [`model`]：领域类型 + **状态机合法性校验**（项目 [`model::ProjectStatus`] / 工作项
//!   [`model::WorkItemStatus`] 看板态机 / 绩效评审 [`model::ReviewStatus`] / 1on1
//!   [`model::OneOnOneStatus`]）+ 强类型 [`model::KeyResult`]（含按 metric 算进度的纯函数）。
//!   纯类型 + 纯函数·无 DB·可单测。
//! - [`engine`]：纯逻辑聚合引擎——项目进度（done/counted）、OKR 目标进度（KR 加权平均）、
//!   OKR 对齐树 rollup（父=自身×权重 + 子目标均混）、绩效 KPI 加权达成率、状态流转校验。
//!   纯函数·无 DB·便于单测。
//! - [`store`]：内置 PG `project` schema 持久化（项目 / 工作项 / 里程碑 / OKR / KPI / 评审 /
//!   1on1 CRUD + 状态流转走引擎校验 + 进度由引擎重算写回缓存列·`sqlx::query` 运行时检查·
//!   禁 `query!` 编译期宏·对齐 office-approval 风格）。
//! - [`capability`]：项目 / OKR / 绩效能力注册（让 agent 自知"我能建项目 / 管工作项 / 定 OKR /
//!   评绩效"·绩效评分提交标 approval_required）。
//!
//! # 重写取舍（诚实标注·EOS 源未生产验证）
//! - **重写增强（第一性）**：
//!   - OKR `KeyResult` 从 EOS 无结构 JSONB → 强类型（metric numeric/percentage/boolean +
//!     start/current/target/weight + 按 metric 算进度），目标进度按 KR 加权平均聚合；
//!     补 `parent_objective_id` 支持公司→部门→个人 OKR 对齐树（EOS 完全没有）。
//!   - 项目 / 工作项 / 评审 / 1on1 状态从 EOS 自由字符串 → 显式枚举 + `can_transition_to`
//!     状态机（EOS 把转移合法性散在 handler 里隐式校）。
//!   - 项目 `progress` 从 EOS 常存 0.0 → 由工作项 done/counted 真实聚合写回。
//! - **删（多租户外壳）**：enterprise_organizations 外键、org WHERE 过滤、space_id 耦合、
//!   bonus_coefficient 表（薪酬系数是 HR/finance 域·本 crate 只到绩效评审·不越界算奖金）。
//! - **桩 / 简化（边界外不深建）**：里程碑达成判定（reached/missed）留为显式 set 接口·
//!   不自动按 work_item_ids 全 done 推达（自动推达留 API 层或后续批次按需接）；
//!   工作项依赖（EOS work_item_dependencies）本批次未建（依赖图调度是后续事·标桩）；
//!   绩效 KPI 加权评分由 [`engine::kpi_weighted_attainment`] 算出 0~1 建议达成率，
//!   实际 `overall_score` 由评审人最终拍（引擎只给建议·不强制覆盖人判断）。
//!
//! # schema 策略
//! 独立 `project` schema（同内置 PG 进程·与 office/approval/fapiao/gating/memory 隔离）。
//! 首启幂等自建（[`store::ProjectStore::ensure_schema`]·与 `migrations/0001_project_schema.sql`
//! 一致·CLAUDE.md migration 铁律：不复制 EOS 多文件·本 crate 独立 4 位前缀编号）。
//!
//! # 验证状态（诚实）
//! - 纯类型 / 引擎单测（状态机合法非法转移、OKR 进度加权聚合、对齐 rollup、项目进度聚合、
//!   KPI 加权达成）本机 cargo test 应过（不依赖 DB）。
//! - [`store`] 的 DB CRUD **未真机跑过**（需内置 PG·真验在宇上 / 集成测试·本批次标桩待验）。

pub mod capability;
pub mod engine;
pub mod model;
pub mod store;

pub use capability::register_project_capabilities;
pub use engine::{
    kpi_weighted_attainment, objective_progress, objective_rollup, project_progress,
    transition_project, transition_work_item, ProjectEngineError,
};
pub use model::{
    KeyResult, KeyResultMetric, Kpi, KpiStatus, Milestone, MilestoneStatus, ModelError, Objective,
    OkrPeriod, OneOnOne, OneOnOneStatus, PerfPeriod, PerformanceReview, PrincipalRef, Project,
    ProjectStatus, ReviewStatus, WorkItem, WorkItemPriority, WorkItemStatus, WorkItemType,
};
pub use store::{ProjectStore, ProjectStoreError, PROJECT_SCHEMA};

// ===================== 统一 dispatch 入口 =====================

/// 项目/OKR/绩效域 dispatch（capability id → store 方法）。
///
/// 支持的 capability id（对应 [`capability::capability_ids`]）：
/// - `office.project.manage_project`      → `ProjectStore::create_project` / `list_projects`
/// - `office.project.transition_project`  → `ProjectStore::transition_project`
/// - `office.project.manage_work_item`    → `ProjectStore::create_work_item` / `list_work_items`
/// - `office.project.transition_work_item`→ `ProjectStore::transition_work_item`
/// - `office.project.manage_milestone`    → `ProjectStore::create_milestone` / `list_milestones` / `set_milestone_status`
/// - `office.project.manage_objective`    → `ProjectStore::create_objective` / `list_objectives`
/// - `office.project.update_key_result`   → `ProjectStore::update_key_result`
/// - `office.project.manage_kpi`          → `ProjectStore::create_kpi` / `list_kpis`
/// - `office.project.manage_review`       → `ProjectStore::create_review` / `transition_review` / `set_review_content`
/// - `office.project.submit_review`       → `ProjectStore::transition_review`（→ submitted）
/// - `office.project.manage_one_on_one`   → `ProjectStore::create_one_on_one` / `complete_one_on_one`
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &office_suite_core::InstanceContext,
    backend: &office_suite_core::OfficePgBackend,
) -> Result<serde_json::Value, office_suite_core::OfficeDispatchError> {
    use capability::capability_ids;
    use office_suite_core::OfficeDispatchError;
    let pool = backend.pool().clone();
    let store = ProjectStore::new(pool, ctx);

    match cap_id {
        // ---- 项目 ----
        capability_ids::MANAGE_PROJECT => {
            #[derive(serde::Deserialize)]
            struct ManageProjectArgs {
                action: String,
                name: Option<String>,
                description: Option<String>,
                owner: Option<PrincipalRefWire>,
                start_date: Option<chrono::NaiveDate>,
                end_date: Option<chrono::NaiveDate>,
                status_filter: Option<String>,
            }
            let a: ManageProjectArgs = serde_json::from_value(args)?;
            match a.action.as_str() {
                "create" => {
                    let name = a
                        .name
                        .ok_or_else(|| OfficeDispatchError::Validation("name required".into()))?;
                    let owner_wire = a
                        .owner
                        .ok_or_else(|| OfficeDispatchError::Validation("owner required".into()))?;
                    let owner = PrincipalRef::new(owner_wire.principal_id, owner_wire.principal_type);
                    let proj = store
                        .create_project(
                            &name,
                            a.description.as_deref(),
                            &owner,
                            a.start_date,
                            a.end_date,
                        )
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(proj)?)
                }
                "list" => {
                    let status_filter = a
                        .status_filter
                        .as_deref()
                        .map(|s| ProjectStatus::parse(s))
                        .transpose()
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let list = store
                        .list_projects(status_filter)
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(list)?)
                }
                other => Err(OfficeDispatchError::Validation(format!(
                    "unknown manage_project action: {other}"
                ))),
            }
        }

        capability_ids::TRANSITION_PROJECT => {
            #[derive(serde::Deserialize)]
            struct TransProjectArgs {
                project_id: String,
                to: String,
            }
            let a: TransProjectArgs = serde_json::from_value(args)?;
            let to = ProjectStatus::parse(&a.to)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let proj = store
                .transition_project(&a.project_id, to)
                .await
                .map_err(|e| map_project_err(e))?;
            Ok(serde_json::to_value(proj)?)
        }

        // ---- 工作项 ----
        capability_ids::MANAGE_WORK_ITEM => {
            #[derive(serde::Deserialize)]
            struct ManageWorkItemArgs {
                action: String,
                project_id: Option<String>,
                item_type: Option<String>,
                title: Option<String>,
                description: Option<String>,
                priority: Option<String>,
                assignee: Option<PrincipalRefWire>,
                parent_id: Option<String>,
                due_date: Option<chrono::NaiveDate>,
                #[serde(default)]
                tags: Vec<String>,
                created_by: Option<PrincipalRefWire>,
            }
            let a: ManageWorkItemArgs = serde_json::from_value(args)?;
            match a.action.as_str() {
                "create" => {
                    let project_id = a.project_id.ok_or_else(|| {
                        OfficeDispatchError::Validation("project_id required".into())
                    })?;
                    let title = a
                        .title
                        .ok_or_else(|| OfficeDispatchError::Validation("title required".into()))?;
                    let item_type_str = a.item_type.unwrap_or_else(|| "task".into());
                    let item_type = WorkItemType::parse(&item_type_str)
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let priority_str = a.priority.unwrap_or_else(|| "medium".into());
                    let priority = WorkItemPriority::parse(&priority_str)
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let assignee = a
                        .assignee
                        .map(|w| PrincipalRef::new(w.principal_id, w.principal_type));
                    let created_by_wire = a.created_by.ok_or_else(|| {
                        OfficeDispatchError::Validation("created_by required".into())
                    })?;
                    let created_by =
                        PrincipalRef::new(created_by_wire.principal_id, created_by_wire.principal_type);
                    let wi = store
                        .create_work_item(
                            &project_id,
                            item_type,
                            &title,
                            a.description.as_deref(),
                            priority,
                            assignee.as_ref(),
                            a.parent_id.as_deref(),
                            a.due_date,
                            &a.tags,
                            &created_by,
                        )
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(wi)?)
                }
                "list" => {
                    let project_id = a.project_id.ok_or_else(|| {
                        OfficeDispatchError::Validation("project_id required".into())
                    })?;
                    let list = store
                        .list_work_items(&project_id)
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(list)?)
                }
                other => Err(OfficeDispatchError::Validation(format!(
                    "unknown manage_work_item action: {other}"
                ))),
            }
        }

        capability_ids::TRANSITION_WORK_ITEM => {
            #[derive(serde::Deserialize)]
            struct TransWorkItemArgs {
                work_item_id: String,
                to: String,
            }
            let a: TransWorkItemArgs = serde_json::from_value(args)?;
            let to = WorkItemStatus::parse(&a.to)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let wi = store
                .transition_work_item(&a.work_item_id, to)
                .await
                .map_err(|e| map_project_err(e))?;
            Ok(serde_json::to_value(wi)?)
        }

        // ---- 里程碑 ----
        capability_ids::MANAGE_MILESTONE => {
            #[derive(serde::Deserialize)]
            struct ManageMilestoneArgs {
                action: String,
                project_id: Option<String>,
                milestone_id: Option<String>,
                name: Option<String>,
                description: Option<String>,
                target_date: Option<chrono::NaiveDate>,
                #[serde(default)]
                work_item_ids: Vec<String>,
                status: Option<String>,
            }
            let a: ManageMilestoneArgs = serde_json::from_value(args)?;
            match a.action.as_str() {
                "create" => {
                    let project_id = a.project_id.ok_or_else(|| {
                        OfficeDispatchError::Validation("project_id required".into())
                    })?;
                    let name = a
                        .name
                        .ok_or_else(|| OfficeDispatchError::Validation("name required".into()))?;
                    let target_date = a.target_date.ok_or_else(|| {
                        OfficeDispatchError::Validation("target_date required".into())
                    })?;
                    let ms = store
                        .create_milestone(
                            &project_id,
                            &name,
                            a.description.as_deref(),
                            target_date,
                            &a.work_item_ids,
                        )
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(ms)?)
                }
                "list" => {
                    let project_id = a.project_id.ok_or_else(|| {
                        OfficeDispatchError::Validation("project_id required".into())
                    })?;
                    let list = store
                        .list_milestones(&project_id)
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(list)?)
                }
                "set_status" => {
                    let ms_id = a.milestone_id.ok_or_else(|| {
                        OfficeDispatchError::Validation("milestone_id required".into())
                    })?;
                    let status_str = a.status.ok_or_else(|| {
                        OfficeDispatchError::Validation("status required".into())
                    })?;
                    let status = MilestoneStatus::parse(&status_str)
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let ms = store
                        .set_milestone_status(&ms_id, status)
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(ms)?)
                }
                other => Err(OfficeDispatchError::Validation(format!(
                    "unknown manage_milestone action: {other}"
                ))),
            }
        }

        // ---- OKR ----
        capability_ids::MANAGE_OBJECTIVE => {
            #[derive(serde::Deserialize)]
            struct ManageObjectiveArgs {
                action: String,
                title: Option<String>,
                owner: Option<PrincipalRefWire>,
                period: Option<String>,
                #[serde(default)]
                key_results: Vec<KeyResult>,
                project_id: Option<String>,
                parent_objective_id: Option<String>,
                objective_id: Option<String>,
            }
            let a: ManageObjectiveArgs = serde_json::from_value(args)?;
            match a.action.as_str() {
                "create" => {
                    let title = a
                        .title
                        .ok_or_else(|| OfficeDispatchError::Validation("title required".into()))?;
                    let owner_wire = a
                        .owner
                        .ok_or_else(|| OfficeDispatchError::Validation("owner required".into()))?;
                    let owner = PrincipalRef::new(owner_wire.principal_id, owner_wire.principal_type);
                    let period_str = a
                        .period
                        .ok_or_else(|| OfficeDispatchError::Validation("period required".into()))?;
                    // OkrPeriod 是自由字符串 newtype（无 parse·直接包装）。
                    let period = OkrPeriod(period_str);
                    let obj = store
                        .create_objective(
                            &title,
                            &owner,
                            &period,
                            a.key_results,
                            a.project_id.as_deref(),
                            a.parent_objective_id.as_deref(),
                        )
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(obj)?)
                }
                "list" => {
                    let period_str = a
                        .period
                        .ok_or_else(|| OfficeDispatchError::Validation("period required".into()))?;
                    let period = OkrPeriod(period_str);
                    let list = store
                        .list_objectives(&period)
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(list)?)
                }
                "get" => {
                    let obj_id = a.objective_id.ok_or_else(|| {
                        OfficeDispatchError::Validation("objective_id required".into())
                    })?;
                    let obj = store
                        .get_objective(&obj_id)
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(obj)?)
                }
                other => Err(OfficeDispatchError::Validation(format!(
                    "unknown manage_objective action: {other}"
                ))),
            }
        }

        capability_ids::UPDATE_KEY_RESULT => {
            #[derive(serde::Deserialize)]
            struct UpdateKrArgs {
                objective_id: String,
                kr_id: String,
                current_value: f64,
            }
            let a: UpdateKrArgs = serde_json::from_value(args)?;
            let new_progress = store
                .update_key_result(&a.objective_id, &a.kr_id, a.current_value)
                .await
                .map_err(|e| map_project_err(e))?;
            Ok(serde_json::json!({
                "objective_id": a.objective_id,
                "kr_id": a.kr_id,
                "new_progress": new_progress,
            }))
        }

        // ---- KPI ----
        capability_ids::MANAGE_KPI => {
            #[derive(serde::Deserialize)]
            struct ManageKpiArgs {
                action: String,
                period: Option<String>,
                employee: Option<PrincipalRefWire>,
                manager: Option<PrincipalRefWire>,
                title: Option<String>,
                metric_key: Option<String>,
                target_value: Option<f64>,
                unit: Option<String>,
                #[serde(default = "default_weight")]
                weight: f64,
                source_objective_id: Option<String>,
                created_by: Option<PrincipalRefWire>,
                // for list
                kpi_period: Option<String>,
                kpi_employee: Option<PrincipalRefWire>,
            }
            fn default_weight() -> f64 {
                1.0
            }
            let a: ManageKpiArgs = serde_json::from_value(args)?;
            match a.action.as_str() {
                "create" => {
                    let period_str = a
                        .period
                        .ok_or_else(|| OfficeDispatchError::Validation("period required".into()))?;
                    // PerfPeriod 是自由字符串 newtype（无 parse·直接包装）。
                    let period = PerfPeriod::new(period_str);
                    let emp_wire = a.employee.ok_or_else(|| {
                        OfficeDispatchError::Validation("employee required".into())
                    })?;
                    let employee = PrincipalRef::new(emp_wire.principal_id, emp_wire.principal_type);
                    let mgr_wire = a.manager.ok_or_else(|| {
                        OfficeDispatchError::Validation("manager required".into())
                    })?;
                    let manager = PrincipalRef::new(mgr_wire.principal_id, mgr_wire.principal_type);
                    let title = a
                        .title
                        .ok_or_else(|| OfficeDispatchError::Validation("title required".into()))?;
                    let metric_key = a.metric_key.ok_or_else(|| {
                        OfficeDispatchError::Validation("metric_key required".into())
                    })?;
                    let target_value = a.target_value.ok_or_else(|| {
                        OfficeDispatchError::Validation("target_value required".into())
                    })?;
                    let created_by_wire = a.created_by.ok_or_else(|| {
                        OfficeDispatchError::Validation("created_by required".into())
                    })?;
                    let created_by =
                        PrincipalRef::new(created_by_wire.principal_id, created_by_wire.principal_type);
                    let kpi = store
                        .create_kpi(
                            &period,
                            &employee,
                            &manager,
                            &title,
                            &metric_key,
                            target_value,
                            a.unit.as_deref(),
                            a.weight,
                            a.source_objective_id.as_deref(),
                            &created_by,
                        )
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(kpi)?)
                }
                "list" => {
                    let period_str = a.kpi_period.ok_or_else(|| {
                        OfficeDispatchError::Validation("kpi_period required for list".into())
                    })?;
                    let period = PerfPeriod::new(period_str);
                    let emp_wire = a.kpi_employee.ok_or_else(|| {
                        OfficeDispatchError::Validation("kpi_employee required for list".into())
                    })?;
                    let emp = PrincipalRef::new(emp_wire.principal_id, emp_wire.principal_type);
                    let list = store
                        .list_kpis(&period, &emp)
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(list)?)
                }
                other => Err(OfficeDispatchError::Validation(format!(
                    "unknown manage_kpi action: {other}"
                ))),
            }
        }

        // ---- 绩效评审 ----
        capability_ids::MANAGE_REVIEW => {
            #[derive(serde::Deserialize)]
            struct ManageReviewArgs {
                action: String,
                // create
                period: Option<String>,
                employee: Option<PrincipalRefWire>,
                manager: Option<PrincipalRefWire>,
                created_by: Option<PrincipalRefWire>,
                #[serde(default)]
                kpi_ids: Vec<String>,
                #[serde(default)]
                objective_ids: Vec<String>,
                // transition / set_content
                review_id: Option<String>,
                to: Option<String>,
                overall_score: Option<f64>,
                summary: Option<String>,
                #[serde(default)]
                strengths: Vec<String>,
                #[serde(default)]
                improvements: Vec<String>,
            }
            let a: ManageReviewArgs = serde_json::from_value(args)?;
            match a.action.as_str() {
                "create" => {
                    let period_str = a
                        .period
                        .ok_or_else(|| OfficeDispatchError::Validation("period required".into()))?;
                    let period = PerfPeriod::new(period_str);
                    let emp_wire = a.employee.ok_or_else(|| {
                        OfficeDispatchError::Validation("employee required".into())
                    })?;
                    let employee = PrincipalRef::new(emp_wire.principal_id, emp_wire.principal_type);
                    let mgr_wire = a.manager.ok_or_else(|| {
                        OfficeDispatchError::Validation("manager required".into())
                    })?;
                    let manager = PrincipalRef::new(mgr_wire.principal_id, mgr_wire.principal_type);
                    let created_by_wire = a.created_by.ok_or_else(|| {
                        OfficeDispatchError::Validation("created_by required".into())
                    })?;
                    let created_by =
                        PrincipalRef::new(created_by_wire.principal_id, created_by_wire.principal_type);
                    let review = store
                        .create_review(
                            &period,
                            &employee,
                            &manager,
                            &a.kpi_ids,
                            &a.objective_ids,
                            &created_by,
                        )
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(review)?)
                }
                "transition" => {
                    let review_id = a.review_id.ok_or_else(|| {
                        OfficeDispatchError::Validation("review_id required".into())
                    })?;
                    let to_str = a
                        .to
                        .ok_or_else(|| OfficeDispatchError::Validation("to required".into()))?;
                    let to = ReviewStatus::parse(&to_str)
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let review = store
                        .transition_review(&review_id, to)
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(review)?)
                }
                "set_content" => {
                    let review_id = a.review_id.ok_or_else(|| {
                        OfficeDispatchError::Validation("review_id required".into())
                    })?;
                    let review = store
                        .set_review_content(
                            &review_id,
                            a.overall_score,
                            a.summary.as_deref(),
                            &a.strengths,
                            &a.improvements,
                        )
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(review)?)
                }
                other => Err(OfficeDispatchError::Validation(format!(
                    "unknown manage_review action: {other}"
                ))),
            }
        }

        capability_ids::SUBMIT_REVIEW => {
            // 高敏能力：已经通过 approval_required gate，直接走 transition → submitted。
            #[derive(serde::Deserialize)]
            struct SubmitReviewArgs {
                review_id: String,
                overall_score: Option<f64>,
                summary: Option<String>,
                #[serde(default)]
                strengths: Vec<String>,
                #[serde(default)]
                improvements: Vec<String>,
            }
            let a: SubmitReviewArgs = serde_json::from_value(args)?;
            // 先写内容（含综合评分），再提交（→ submitted 状态）。
            store
                .set_review_content(
                    &a.review_id,
                    a.overall_score,
                    a.summary.as_deref(),
                    &a.strengths,
                    &a.improvements,
                )
                .await
                .map_err(|e| map_project_err(e))?;
            let review = store
                .transition_review(&a.review_id, ReviewStatus::Submitted)
                .await
                .map_err(|e| map_project_err(e))?;
            Ok(serde_json::to_value(review)?)
        }

        // ---- 1on1 ----
        capability_ids::MANAGE_ONE_ON_ONE => {
            #[derive(serde::Deserialize)]
            struct ManageOneOnOneArgs {
                action: String,
                // create
                period: Option<String>,
                employee: Option<PrincipalRefWire>,
                manager: Option<PrincipalRefWire>,
                scheduled_for: Option<chrono::NaiveDate>,
                #[serde(default)]
                agenda: Vec<String>,
                created_by: Option<PrincipalRefWire>,
                // complete
                one_on_one_id: Option<String>,
                notes: Option<String>,
                #[serde(default)]
                action_items: Vec<String>,
            }
            let a: ManageOneOnOneArgs = serde_json::from_value(args)?;
            match a.action.as_str() {
                "create" => {
                    let period_str = a
                        .period
                        .ok_or_else(|| OfficeDispatchError::Validation("period required".into()))?;
                    let period = PerfPeriod::new(period_str);
                    let emp_wire = a.employee.ok_or_else(|| {
                        OfficeDispatchError::Validation("employee required".into())
                    })?;
                    let employee = PrincipalRef::new(emp_wire.principal_id, emp_wire.principal_type);
                    let mgr_wire = a.manager.ok_or_else(|| {
                        OfficeDispatchError::Validation("manager required".into())
                    })?;
                    let manager = PrincipalRef::new(mgr_wire.principal_id, mgr_wire.principal_type);
                    let scheduled_for = a.scheduled_for.ok_or_else(|| {
                        OfficeDispatchError::Validation("scheduled_for required".into())
                    })?;
                    let created_by_wire = a.created_by.ok_or_else(|| {
                        OfficeDispatchError::Validation("created_by required".into())
                    })?;
                    let created_by =
                        PrincipalRef::new(created_by_wire.principal_id, created_by_wire.principal_type);
                    let oo = store
                        .create_one_on_one(
                            &period,
                            &employee,
                            &manager,
                            scheduled_for,
                            &a.agenda,
                            &created_by,
                        )
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(oo)?)
                }
                "complete" => {
                    let id = a.one_on_one_id.ok_or_else(|| {
                        OfficeDispatchError::Validation("one_on_one_id required".into())
                    })?;
                    let oo = store
                        .complete_one_on_one(&id, a.notes.as_deref(), &a.action_items)
                        .await
                        .map_err(|e| map_project_err(e))?;
                    Ok(serde_json::to_value(oo)?)
                }
                other => Err(OfficeDispatchError::Validation(format!(
                    "unknown manage_one_on_one action: {other}"
                ))),
            }
        }

        other => Err(office_suite_core::OfficeDispatchError::UnknownCapability(
            other.to_string(),
        )),
    }
}

// ---- 辅助：ProjectStoreError → OfficeDispatchError ----

fn map_project_err(e: ProjectStoreError) -> office_suite_core::OfficeDispatchError {
    use office_suite_core::OfficeDispatchError;
    match e {
        ProjectStoreError::Engine(_) => OfficeDispatchError::Engine(e.to_string()),
        ProjectStoreError::Validation(msg) => OfficeDispatchError::Validation(msg),
        _ => OfficeDispatchError::Store(e.to_string()),
    }
}

// ---- 内部 wire 类型 ----

#[derive(serde::Deserialize)]
struct PrincipalRefWire {
    principal_id: String,
    principal_type: String,
}
