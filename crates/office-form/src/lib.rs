//! office-form — AgentOS X 办公套件 · 表单 / 低代码（A-15 重塑搬）。
//!
//! 提取自 EOS control-plane 表单 / 低代码领域（migration `0026_docs_forms` /
//! `0051_form_submissions` / `0052_form_field_library` / `0053_form_fill_links` /
//! `0064_low_code_business_system_closure` / `0066_low_code_automation_run_lifecycle`），
//! **删多租户 org 外壳**重塑成单机单租户（`organization_id` 退化为
//! [`office_suite_core::InstanceContext`] 的实例级常量）。
//!
//! # 模块
//! - [`model`]：领域类型（字段定义 / 控件类型 / 校验规则 / 表单模板 / 提交 / 填写链接 /
//!   低代码数据模型·记录 / 自动化触发·动作·规则·运行）+ 纯函数（触发匹配 / 链接可用 /
//!   run 状态机）。无 DB 依赖·可单测。
//! - [`engine`]：**字段校验引擎**（必填 / 类型 / 长度 / 数值范围 / 正则 / 选项枚举·逐字段错误清单）
//!   + 轻量正则子集 [`engine::regex_lite_matches`]（无第三方 regex 依赖）。表单提交与数据记录共用。
//! - [`store`]：内置 PG `form` schema 持久化（模板 / 字段库 / 提交[带校验] / 填写链接 /
//!   数据模型·记录[带校验] / 自动化规则 / run 生命周期[幂等]）·`sqlx::query` 运行时检查·禁宏。
//! - [`capability`]：表单 / 低代码能力注册（agent 自知）。
//!
//! # 重塑取舍（诚实标注·EOS 源全新未生产验证·高风险）
//! - **EOS 现状**：表单 / 字段库 / 提交 / 填写链接 / 低代码全是 JSONB 表壳，**无服务端字段校验、
//!   无触发匹配、无动作执行、无 run 生命周期逻辑**（0066 只有 run 表 + 幂等唯一键）。
//! - **本 crate 增强重塑（真做）**：
//!   - 字段校验引擎（[`engine::validate_submission`]）——表单提交 / 数据记录写入都先过校验。
//!   - 自动化触发匹配（[`model::AutomationTrigger::matches`]）+ 事件派发入队（[`store::FormStore::dispatch_event`]）
//!     + run 幂等 + run 状态机（queued→running→succeeded/failed）。
//! - **刻意标桩（不贪大·避免低代码引擎贪大）**：
//!   - 低代码只做"数据模型 schema + 数据记录 CRUD + 视图 JSON 原样存"，**不做**可视化页面编排
//!     运行时 / 页面渲染 / 查询 DSL（`views` 字段原样存取不解释）。
//!   - 自动化**动作真正执行留桩**：`dispatch_event` 只完成"匹配 + 入队 queued run"；
//!     发邮件 / 调审批 / 写记录 / webhook 的真实副作用由编排层在 [`store::FormStore::start_run`] /
//!     [`store::FormStore::complete_run`] / [`store::FormStore::fail_run`] 间落地，本 crate 不执行外部副作用。
//!   - 正则只支持轻量子集（`^ $ . \d \w + *`）·不支持的特性降级为"通过"（不阻断合法提交）。
//!
//! # schema 策略
//! 独立 `form` schema（同内置 PG 进程·与 office/fapiao/gating/approval/memory 隔离）。
//! 首启幂等自建（[`store::FormStore::ensure_schema`]·与 `migrations/0001_form_schema.sql` 一致）。

pub mod capability;
pub mod engine;
pub mod model;
pub mod store;

pub use capability::register_form_capabilities;
pub use engine::{regex_lite_matches, validate_submission, FieldError, ValidationError};
pub use model::{
    AutomationAction, AutomationRule, AutomationRun, AutomationTrigger, ControlType, DataModel,
    DataRecord, FieldCondition, FieldDef, FieldLibraryEntry, FieldRules, FillLink, FillLinkStatus,
    FormSubmission, FormTemplate, ModelError, PrincipalRef, RuleStatus, RunStatus, SubmissionStatus,
    TriggerType,
};
pub use store::{FormStore, FormStoreError, FORM_SCHEMA};

// ── capability dispatch ───────────────────────────────────────────────────────

/// 表单 / 低代码 capability 路由入口。
///
/// 每个 cap_id 对应一个 FormStore 方法；args 结构如下（各 cap 分开注释）。
/// - `office.form.manage_template`：`{"action":"create"|"update"|"list", "name"?:str, "template_id"?:str, "fields"?:Value, "limit"?:i64}`
/// - `office.form.manage_field_library`：`{"action":"upsert"|"list", "field"?:Value(FieldDef), "principal_id"?:str, "principal_type"?:str}`
/// - `office.form.submit`：`{"template_id":str, "submitted_by_principal_id":str, "submitted_by_principal_type":str, "form_data":Value}`
/// - `office.form.manage_fill_link`：`{"action":"create"|"disable"|"submit_via_link", "template_id"?:str, "link_id"?:str, "token"?:str, "submitted_by_principal_id"?:str, "submitted_by_principal_type"?:str, "form_data"?:Value}`
/// - `office.form.manage_data_model`：`{"action":"create"|"get"|"list_records", "name"?:str, "model_id"?:str, "fields"?:Value, "views"?:Value, "principal_id"?:str, "principal_type"?:str, "limit"?:i64}`
/// - `office.form.write_record`：`{"model_id":str, "data":Value, "created_by_principal_id":str, "created_by_principal_type":str}`
/// - `office.form.manage_automation`：`{"action":"create"|"disable"|"enable", "name"?:str, "rule_id"?:str, "trigger"?:Value(AutomationTrigger), "action_config"?:Value(AutomationAction), "principal_id"?:str, "principal_type"?:str}`
/// - `office.form.dispatch_automation`：`{"event_type":str(TriggerType), "event_source_id":str, "payload":Value, "idempotency_key":str, "requested_by_principal_id":str, "requested_by_principal_type":str}`
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &office_suite_core::InstanceContext,
    backend: &office_suite_core::OfficePgBackend,
) -> Result<serde_json::Value, office_suite_core::OfficeDispatchError> {
    use capability::capability_ids as ids;
    use model::{
        AutomationAction, AutomationTrigger, FieldDef, PrincipalRef, RuleStatus, TriggerType,
    };
    use office_suite_core::OfficeDispatchError;

    let pool = backend.pool().clone();
    let store = FormStore::new(pool, ctx);

    match cap_id {
        // ── 模板管理 ──────────────────────────────────────────────────────────
        ids::MANAGE_TEMPLATE => {
            let action = args["action"].as_str().unwrap_or("list");
            match action {
                "create" => {
                    let name = args["name"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("name required".into()))?;
                    let fields: Vec<FieldDef> =
                        serde_json::from_value(args["fields"].clone())?;
                    let principal_id = args["principal_id"].as_str().unwrap_or("system");
                    let principal_type = args["principal_type"].as_str().unwrap_or("agent");
                    let by = PrincipalRef::new(principal_id, principal_type);
                    let tpl = store
                        .create_template(name, fields, &by)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(tpl)?)
                }
                "update" => {
                    let template_id = args["template_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("template_id required".into()))?;
                    let name = args["name"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("name required".into()))?;
                    let fields: Vec<FieldDef> =
                        serde_json::from_value(args["fields"].clone())?;
                    let tpl = store
                        .update_template(template_id, name, fields)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(tpl)?)
                }
                "get" => {
                    let template_id = args["template_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("template_id required".into()))?;
                    let tpl = store
                        .get_template(template_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(tpl)?)
                }
                _ => {
                    // 默认 list
                    let limit = args["limit"].as_i64().unwrap_or(20);
                    let list = store
                        .list_templates(limit)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
            }
        }

        // ── 字段库 ────────────────────────────────────────────────────────────
        ids::MANAGE_FIELD_LIBRARY => {
            let action = args["action"].as_str().unwrap_or("list");
            match action {
                "upsert" => {
                    let field: FieldDef = serde_json::from_value(args["field"].clone())?;
                    let principal_id = args["principal_id"].as_str().unwrap_or("system");
                    let principal_type = args["principal_type"].as_str().unwrap_or("agent");
                    let by = PrincipalRef::new(principal_id, principal_type);
                    let entry = store
                        .upsert_field(field, &by)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(entry)?)
                }
                _ => {
                    // 默认 list
                    let list = store
                        .list_fields()
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
            }
        }

        // ── 表单提交（含服务端字段校验） ──────────────────────────────────────
        ids::SUBMIT => {
            let template_id = args["template_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("template_id required".into()))?;
            let principal_id = args["submitted_by_principal_id"].as_str().unwrap_or("system");
            let principal_type = args["submitted_by_principal_type"].as_str().unwrap_or("person");
            let by = PrincipalRef::new(principal_id, principal_type);
            let form_data = args["form_data"].clone();
            let sub = store
                .submit(template_id, &by, form_data)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(sub)?)
        }

        // ── 填写链接管理 ──────────────────────────────────────────────────────
        ids::MANAGE_FILL_LINK => {
            let action = args["action"].as_str().unwrap_or("create");
            match action {
                "create" => {
                    let template_id = args["template_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("template_id required".into()))?;
                    let principal_id = args["principal_id"].as_str().unwrap_or("system");
                    let principal_type = args["principal_type"].as_str().unwrap_or("agent");
                    let by = PrincipalRef::new(principal_id, principal_type);
                    // expires_at 可选（忽略·简化入参）
                    let link = store
                        .create_fill_link(template_id, None, &by)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(link)?)
                }
                "disable" => {
                    let link_id = args["link_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("link_id required".into()))?;
                    store
                        .disable_fill_link(link_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::json!({"ok": true}))
                }
                "submit_via_link" => {
                    let token = args["token"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("token required".into()))?;
                    let principal_id = args["submitted_by_principal_id"].as_str().unwrap_or("anonymous");
                    let principal_type = args["submitted_by_principal_type"].as_str().unwrap_or("person");
                    let by = PrincipalRef::new(principal_id, principal_type);
                    let form_data = args["form_data"].clone();
                    let sub = store
                        .submit_via_link(token, &by, form_data)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(sub)?)
                }
                _ => Err(OfficeDispatchError::Validation(format!("unknown fill_link action: {action}"))),
            }
        }

        // ── 低代码数据模型 ────────────────────────────────────────────────────
        ids::MANAGE_DATA_MODEL => {
            let action = args["action"].as_str().unwrap_or("create");
            match action {
                "create" => {
                    let name = args["name"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("name required".into()))?;
                    let fields: Vec<FieldDef> =
                        serde_json::from_value(args["fields"].clone())?;
                    let views = args["views"].clone();
                    let principal_id = args["principal_id"].as_str().unwrap_or("system");
                    let principal_type = args["principal_type"].as_str().unwrap_or("agent");
                    let by = PrincipalRef::new(principal_id, principal_type);
                    let model = store
                        .create_data_model(name, fields, views, &by)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(model)?)
                }
                "get" => {
                    let model_id = args["model_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("model_id required".into()))?;
                    let model = store
                        .get_data_model(model_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(model)?)
                }
                "list_records" => {
                    let model_id = args["model_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("model_id required".into()))?;
                    let limit = args["limit"].as_i64().unwrap_or(20);
                    let records = store
                        .list_records(model_id, limit)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(records)?)
                }
                _ => Err(OfficeDispatchError::Validation(format!("unknown data_model action: {action}"))),
            }
        }

        // ── 低代码数据记录（含模型字段校验） ──────────────────────────────────
        ids::WRITE_RECORD => {
            let model_id = args["model_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("model_id required".into()))?;
            let data = args["data"].clone();
            let principal_id = args["created_by_principal_id"].as_str().unwrap_or("system");
            let principal_type = args["created_by_principal_type"].as_str().unwrap_or("agent");
            let by = PrincipalRef::new(principal_id, principal_type);
            let record = store
                .create_record(model_id, data, &by)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(record)?)
        }

        // ── 自动化规则管理 ────────────────────────────────────────────────────
        ids::MANAGE_AUTOMATION => {
            let action = args["action"].as_str().unwrap_or("create");
            match action {
                "create" => {
                    let name = args["name"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("name required".into()))?;
                    let trigger: AutomationTrigger =
                        serde_json::from_value(args["trigger"].clone())?;
                    let action_cfg: AutomationAction =
                        serde_json::from_value(args["action_config"].clone())?;
                    let principal_id = args["principal_id"].as_str().unwrap_or("system");
                    let principal_type = args["principal_type"].as_str().unwrap_or("agent");
                    let by = PrincipalRef::new(principal_id, principal_type);
                    let rule = store
                        .create_rule(name, trigger, action_cfg, &by)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(rule)?)
                }
                "disable" => {
                    let rule_id = args["rule_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("rule_id required".into()))?;
                    store
                        .set_rule_status(rule_id, RuleStatus::Disabled)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::json!({"ok": true}))
                }
                "enable" => {
                    let rule_id = args["rule_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("rule_id required".into()))?;
                    store
                        .set_rule_status(rule_id, RuleStatus::Active)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::json!({"ok": true}))
                }
                "list" => {
                    let rules = store
                        .list_active_rules()
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(rules)?)
                }
                _ => Err(OfficeDispatchError::Validation(format!("unknown automation action: {action}"))),
            }
        }

        // ── 事件派发（触发匹配 + 入队 run·动作执行由编排层落地） ──────────────
        ids::DISPATCH_AUTOMATION => {
            let event_type_str = args["event_type"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("event_type required".into()))?;
            let event_type = TriggerType::parse(event_type_str)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let event_source_id = args["event_source_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("event_source_id required".into()))?;
            let payload = args["payload"].clone();
            let idempotency_key = args["idempotency_key"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("idempotency_key required".into()))?;
            let principal_id = args["requested_by_principal_id"].as_str().unwrap_or("system");
            let principal_type = args["requested_by_principal_type"].as_str().unwrap_or("agent");
            let by = PrincipalRef::new(principal_id, principal_type);
            let runs = store
                .dispatch_event(event_type, event_source_id, payload, idempotency_key, &by)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            // 诚实标桩：runs 入队成功，动作真实执行由编排层接 start_run/complete_run/fail_run
            Ok(serde_json::to_value(runs)?)
        }

        _ => Err(OfficeDispatchError::UnknownCapability(cap_id.to_string())),
    }
}
