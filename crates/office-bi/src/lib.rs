//! office-bi — AgentOS X 办公套件 · BI / 报表（A-16 最小重写·单租户）。
//!
//! 提取自 EOS control-plane BI 领域（migration `0021_announcements_reports` /
//! `0085_bi_reporting_closure`）。EOS 源最薄（BI 几乎无独立深建逻辑·主要是表 + 多租户外壳 +
//! datasource 联邦 + 行级掩码 + 导出审批 + 异步 query execution），**最小重写为主、非照搬**：
//!
//! - EOS 是多库联邦 + 行级掩码 + 导出审批 + 异步 query execution（云端多租户 SaaS）；
//! - AgentOS X 是**单机单租户**内置 PG 自洽：BI 只读本机 office schema 视图、无跨库 datasource、
//!   无行级掩码、无导出审批、无异步执行队列。单机本地 BI 价值有限 → 只做轻骨架。
//!
//! `organization_id` 退化为 [`office_suite_core::InstanceContext`] 的实例级常量。
//!
//! # 模块
//! - [`model`]：领域类型（数据集 / 指标 / 仪表板卡片 / 公告 + 聚合算子枚举）+ **纯校验**
//!   （指标聚合合法性 / 仪表板卡片合法性 + 同起点去重）。纯类型 + 纯函数·无 DB 依赖·可单测。
//! - [`engine`]：BI 引擎纯逻辑（指标聚合 SQL 渲染 = 数据集子查询套聚合算子；仪表板卡片解析
//!   = 按 metric_key 关联指标）。纯函数·不碰 DB·可单测。
//! - [`store`]：内置 PG `bi` schema 持久化（数据集 / 指标 / 仪表板 / 公告 CRUD·`sqlx::query`
//!   运行时检查·禁 `query!` 编译期宏·对齐 office-approval 风格）。
//! - [`capability`]：BI 能力注册（让 agent 自知"我能定数据集 / 指标 / 仪表板 / 发公告"）。
//!
//! # 重塑取舍（诚实标注·EOS 源未生产验证）
//! - **搬（领域逻辑重塑）**：数据集（只读 SQL 模板）、指标（聚合定义 = 算子 + 列）、
//!   仪表板（卡片布局引用指标）、公告（发布 / 归档）。
//! - **删（多租户 / 云端重壳）**：org WHERE 过滤、datasource 跨库联邦、行级掩码（masking_policy）、
//!   导出审批（export_approval）、异步 query_execution 队列、公告已读统计（read_count / reads 明细）。
//! - **桩 / 缺口（需后续 / 需真机）**：
//!   - 指标实际**执行**（拿渲染出的 SQL 去内置 PG 跑、缓存结果）未做——本批次只渲染 SQL 字符串，
//!     真执行需内置 PG 起来 + office 各 schema 有数据（标桩·后续批次接执行 + 结果缓存）。
//!   - 列名 / SQL 模板的安全校验：当前把 SQL 模板当**可信本机管理员配置**（单租户·见
//!     [`engine`] 模块安全注记）；开放给非管理员录入前需补列名白名单 / SQL 解析校验。
//!   - 公告通知投递（推到 IM / MAIL）未做——只持久化公告本身。
//!
//! # schema 策略
//! 独立 `bi` schema（同内置 PG 进程·与 office/approval/hr/finance/memory 隔离）。
//! 首启幂等自建（[`store::BiStore::ensure_schema`]·与 `migrations/0001_bi_schema.sql` 一致）。

pub mod capability;
pub mod engine;
pub mod model;
pub mod store;

pub use capability::register_bi_capabilities;
pub use engine::{render_metric_sql, resolve_card, resolve_dashboard, BiEngineError};
pub use model::{
    Aggregation, Announcement, BiStatus, Dashboard, DashboardCard, Dataset, Metric, ModelError,
    PrincipalRef,
};
pub use store::{BiStore, BiStoreError, BI_SCHEMA};

// ===================== 统一 dispatch 入口 =====================

/// BI 域 dispatch（capability id → store 方法）。
///
/// 支持的 capability id（对应 [`capability::capability_ids`]）：
/// - `office.bi.dataset.manage`       → `BiStore::create_dataset` / `get_dataset` / `list_datasets`
/// - `office.bi.metric.manage`        → `BiStore::create_metric` / `get_metric` / `list_metrics`
/// - `office.bi.dashboard.manage`     → `BiStore::create_dashboard` / `get_dashboard` / `list_dashboards`
/// - `office.bi.announcement.publish` → `BiStore::publish_announcement` / `archive_announcement` / `list_announcements`
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &office_suite_core::InstanceContext,
    backend: &office_suite_core::OfficePgBackend,
) -> Result<serde_json::Value, office_suite_core::OfficeDispatchError> {
    use capability::capability_ids;
    use office_suite_core::OfficeDispatchError;
    let pool = backend.pool().clone();
    let store = BiStore::new(pool, ctx);

    match cap_id {
        capability_ids::DATASET_MANAGE => {
            // args: { action: "create"|"get"|"list", dataset_key?, name?, description?, sql_template?, created_by? }
            #[derive(serde::Deserialize)]
            struct DatasetArgs {
                action: String,
                dataset_key: Option<String>,
                name: Option<String>,
                description: Option<String>,
                sql_template: Option<String>,
                created_by: Option<PrincipalRefWire>,
            }
            let a: DatasetArgs = serde_json::from_value(args)?;
            match a.action.as_str() {
                "create" => {
                    let key = a.dataset_key.ok_or_else(|| {
                        OfficeDispatchError::Validation("dataset_key required".into())
                    })?;
                    let name = a
                        .name
                        .ok_or_else(|| OfficeDispatchError::Validation("name required".into()))?;
                    let sql = a.sql_template.ok_or_else(|| {
                        OfficeDispatchError::Validation("sql_template required".into())
                    })?;
                    let by_wire = a.created_by.ok_or_else(|| {
                        OfficeDispatchError::Validation("created_by required".into())
                    })?;
                    let created_by =
                        PrincipalRef::new(by_wire.principal_id, by_wire.principal_type);
                    let ds = store
                        .create_dataset(&key, &name, a.description, &sql, &created_by)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(ds)?)
                }
                "get" => {
                    let key = a.dataset_key.ok_or_else(|| {
                        OfficeDispatchError::Validation("dataset_key required".into())
                    })?;
                    let ds = store
                        .get_dataset(&key)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(ds)?)
                }
                "list" => {
                    let list = store
                        .list_datasets()
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
                other => Err(OfficeDispatchError::Validation(format!(
                    "unknown dataset action: {other}"
                ))),
            }
        }

        capability_ids::METRIC_MANAGE => {
            // args: { action: "create"|"get"|"list", metric_key?, name?, description?, dataset_key?,
            //         aggregation?, column?, unit?, created_by? }
            #[derive(serde::Deserialize)]
            struct MetricArgs {
                action: String,
                metric_key: Option<String>,
                name: Option<String>,
                description: Option<String>,
                dataset_key: Option<String>,
                aggregation: Option<String>,
                column: Option<String>,
                unit: Option<String>,
                created_by: Option<PrincipalRefWire>,
            }
            let a: MetricArgs = serde_json::from_value(args)?;
            match a.action.as_str() {
                "create" => {
                    let metric_key = a.metric_key.ok_or_else(|| {
                        OfficeDispatchError::Validation("metric_key required".into())
                    })?;
                    let name = a
                        .name
                        .ok_or_else(|| OfficeDispatchError::Validation("name required".into()))?;
                    let ds_key = a.dataset_key.ok_or_else(|| {
                        OfficeDispatchError::Validation("dataset_key required".into())
                    })?;
                    let agg_str = a.aggregation.ok_or_else(|| {
                        OfficeDispatchError::Validation("aggregation required".into())
                    })?;
                    let aggregation = Aggregation::parse(&agg_str)
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let column = a
                        .column
                        .ok_or_else(|| OfficeDispatchError::Validation("column required".into()))?;
                    let by_wire = a.created_by.ok_or_else(|| {
                        OfficeDispatchError::Validation("created_by required".into())
                    })?;
                    let created_by =
                        PrincipalRef::new(by_wire.principal_id, by_wire.principal_type);
                    let m = store
                        .create_metric(
                            &metric_key,
                            &name,
                            a.description,
                            &ds_key,
                            aggregation,
                            &column,
                            a.unit,
                            &created_by,
                        )
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(m)?)
                }
                "get" => {
                    let key = a.metric_key.ok_or_else(|| {
                        OfficeDispatchError::Validation("metric_key required".into())
                    })?;
                    let m = store
                        .get_metric(&key)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(m)?)
                }
                "list" => {
                    let list = store
                        .list_metrics()
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
                other => Err(OfficeDispatchError::Validation(format!(
                    "unknown metric action: {other}"
                ))),
            }
        }

        capability_ids::DASHBOARD_MANAGE => {
            // args: { action: "create"|"get"|"list", dashboard_key?, name?, description?, cards?, owner? }
            #[derive(serde::Deserialize)]
            struct DashboardArgs {
                action: String,
                dashboard_key: Option<String>,
                name: Option<String>,
                description: Option<String>,
                #[serde(default)]
                cards: Option<Vec<DashboardCard>>,
                owner: Option<PrincipalRefWire>,
            }
            let a: DashboardArgs = serde_json::from_value(args)?;
            match a.action.as_str() {
                "create" => {
                    let key = a.dashboard_key.ok_or_else(|| {
                        OfficeDispatchError::Validation("dashboard_key required".into())
                    })?;
                    let name = a
                        .name
                        .ok_or_else(|| OfficeDispatchError::Validation("name required".into()))?;
                    let cards = a.cards.unwrap_or_default();
                    let owner_wire = a.owner.ok_or_else(|| {
                        OfficeDispatchError::Validation("owner required".into())
                    })?;
                    let owner = PrincipalRef::new(owner_wire.principal_id, owner_wire.principal_type);
                    let dash = store
                        .create_dashboard(&key, &name, a.description, cards, &owner)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(dash)?)
                }
                "get" => {
                    let key = a.dashboard_key.ok_or_else(|| {
                        OfficeDispatchError::Validation("dashboard_key required".into())
                    })?;
                    let dash = store
                        .get_dashboard(&key)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(dash)?)
                }
                "list" => {
                    let list = store
                        .list_dashboards()
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
                other => Err(OfficeDispatchError::Validation(format!(
                    "unknown dashboard action: {other}"
                ))),
            }
        }

        capability_ids::ANNOUNCEMENT_PUBLISH => {
            // args: { action: "publish"|"archive"|"list", announcement_id?, title?, body?,
            //         published_by?, only_active?, limit? }
            #[derive(serde::Deserialize)]
            struct AnnouncementArgs {
                action: String,
                announcement_id: Option<String>,
                title: Option<String>,
                body: Option<String>,
                published_by: Option<PrincipalRefWire>,
                #[serde(default)]
                only_active: bool,
                #[serde(default = "default_limit")]
                limit: i64,
            }
            fn default_limit() -> i64 {
                50
            }
            let a: AnnouncementArgs = serde_json::from_value(args)?;
            match a.action.as_str() {
                "publish" => {
                    let title = a
                        .title
                        .ok_or_else(|| OfficeDispatchError::Validation("title required".into()))?;
                    let body = a
                        .body
                        .ok_or_else(|| OfficeDispatchError::Validation("body required".into()))?;
                    let by_wire = a.published_by.ok_or_else(|| {
                        OfficeDispatchError::Validation("published_by required".into())
                    })?;
                    let published_by =
                        PrincipalRef::new(by_wire.principal_id, by_wire.principal_type);
                    let ann = store
                        .publish_announcement(&title, &body, &published_by)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(ann)?)
                }
                "archive" => {
                    let id = a.announcement_id.ok_or_else(|| {
                        OfficeDispatchError::Validation("announcement_id required".into())
                    })?;
                    store
                        .archive_announcement(&id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::json!({ "status": "archived", "announcement_id": id }))
                }
                "list" => {
                    let list = store
                        .list_announcements(a.only_active, a.limit)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
                other => Err(OfficeDispatchError::Validation(format!(
                    "unknown announcement action: {other}"
                ))),
            }
        }

        other => Err(OfficeDispatchError::UnknownCapability(other.to_string())),
    }
}

// ---- 内部 wire 类型 ----

#[derive(serde::Deserialize)]
struct PrincipalRefWire {
    principal_id: String,
    principal_type: String,
}
