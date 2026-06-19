//! office-hr — AgentOS X 办公套件 · 人力资源（A-11）。
//!
//! 从 EOS control-plane 提取领域逻辑重塑成**单租户** office crate（删 organization_id WHERE
//! 外壳·组织号退化为 [`office_suite_core::InstanceContext`] 实例级常量）：
//!
//! - [`department`]：部门树（**闭包表 closure table**·祖先/后代/子树查询·移动防环）。
//!   EOS 源（migration 0019）是扁平 `parent_id` 邻接表·无递归查询·无防环；本 crate 趁 0 数据
//!   重塑成正式闭包表（增强·非照搬）。
//! - [`position`]：岗位 + 汇报线（重塑自 migration 0054·实线/虚线汇报）。
//! - [`employee`]：员工档案 + 入离职/异动 lifecycle（重塑自 migration 0022 + 0084·
//!   审批状态机 pending→approved/rejected/withdrawn·approved 回写档案）。
//! - [`attendance`]：考勤记录 + 请假（重塑自 migration 0022 + 0057·请假状态机·可关联 office-approval）。
//! - [`capability`]：HR 能力注册（agent 自知）。
//!
//! # schema 策略
//! 独立 `hr` schema（同内置 PG 进程·与 office/fapiao/gating/memory 隔离）。各 store 首启
//! 幂等 `ensure_schema`（与 `migrations/0001_hr_schema.sql` 一致）。
//!
//! # 诚实标
//! - EOS 源未经生产验证；重塑可能丢部分边角语义（如 EOS 的 attendance_adjustment_requests /
//!   trip/overtime requests 暂未搬入·属考勤工作流细分·后续按需补）。
//! - 部门闭包表是**增强**（EOS 原本只有邻接表）；闭包维护算法（创建/移动/删子树）已实现并单测。
//! - DB 集成测试在 `HR_DATABASE_URL` 未设时 graceful skip（真测在宇 Linux）；纯逻辑单测
//!   （状态机/枚举 roundtrip）本机 cargo test 即跑。
//! - 请假/异动审批本 crate 只实现单步状态机；多步/模板审批挂 office-approval（尚未交付时为占位关联）。

pub mod attendance;
pub mod capability;
pub mod department;
pub mod employee;
pub mod position;

pub use attendance::{
    AttendanceRecord, AttendanceStatus, AttendanceStore, LeaveRequest, LeaveStatus,
};
pub use capability::{capability_ids, register_hr_capabilities};
pub use department::{
    Department, DepartmentStatus, DepartmentStore, HrError, HR_SCHEMA,
};
pub use employee::{
    EmployeeProfile, EmployeeStatus, EmployeeStore, LifecycleChange, LifecycleChangeStatus,
    LifecycleChangeType,
};
pub use position::{
    JobPosition, PositionStore, ReportingLine, ReportingRelationship,
};

// ── capability dispatch ───────────────────────────────────────────────────────

/// HR capability 路由入口。
///
/// args 结构（各 cap 分开）：
/// - `office.hr.department.manage`：`{"action":"create"|"list"|"move"|"archive"|"subtree"|"ancestors"|"descendants", "name"?:str, "department_id"?:str, "parent_id"?:str|null, "manager_principal_id"?:str}`
/// - `office.hr.position.manage`：`{"action":"create"|"list"|"set_reporting_line", "title"?:str, "job_family"?:str, "job_level"?:str, "rank_order"?:i32, "description"?:str, "employee_principal_id"?:str, "manager_principal_id"?:str, "relationship"?:"direct"|"dotted"}`
/// - `office.hr.employee.manage`：`{"action":"create"|"get"|"list_by_department"|"open_lifecycle_change", "principal_id"?:str, "employee_id"?:str, "department_id"?:str, "position"?:str, "employee_number"?:str, "hire_date"?:str(YYYY-MM-DD), "change_type"?:str, "effective_date"?:str, "to_department_id"?:str, "to_position"?:str, "reviewer_principal_id"?:str}`
/// - `office.hr.attendance.record`：`{"action":"punch"|"list", "employee_id":str, "date":str(YYYY-MM-DD), "clock_in"?:str(RFC3339), "clock_out"?:str(RFC3339), "status"?:str, "from"?:str, "to"?:str}`
/// - `office.hr.leave.submit`：`{"applicant_principal_id":str, "leave_type":str, "start_date":str(YYYY-MM-DD), "end_date":str(YYYY-MM-DD), "reason"?:str}`
/// - `office.hr.leave.decide`（approval_required）：`{"leave_id":str, "decision":"approved"|"rejected"|"withdrawn", "approver_principal_id":str, "comment"?:str}`
/// - `office.hr.lifecycle.decide`（approval_required）：`{"change_id":str, "decision":"approved"|"rejected"|"withdrawn", "comment"?:str}`
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &office_suite_core::InstanceContext,
    backend: &office_suite_core::OfficePgBackend,
) -> Result<serde_json::Value, office_suite_core::OfficeDispatchError> {
    use capability::capability_ids as ids;
    use employee::LifecycleChangeType;
    use attendance::{AttendanceStatus, LeaveStatus};
    use position::ReportingRelationship;
    use office_suite_core::OfficeDispatchError;

    let pool = backend.pool().clone();

    match cap_id {
        // ── 部门管理（闭包表） ────────────────────────────────────────────────
        ids::DEPARTMENT_MANAGE => {
            let store = DepartmentStore::new(pool, ctx);
            let action = args["action"].as_str().unwrap_or("list");
            match action {
                "create" => {
                    let name = args["name"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("name required".into()))?;
                    // parent_id 可为 null（根部门）
                    let parent_id = args["parent_id"].as_str();
                    let manager_principal_id = args["manager_principal_id"].as_str();
                    let dept = store
                        .create_department(name, parent_id, manager_principal_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(dept)?)
                }
                "list" => {
                    let list = store
                        .list_departments()
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
                "move" => {
                    let department_id = args["department_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("department_id required".into()))?;
                    // new_parent_id=null 升为根
                    let new_parent_id = args["new_parent_id"].as_str();
                    let dept = store
                        .move_department(department_id, new_parent_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(dept)?)
                }
                "archive" => {
                    let department_id = args["department_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("department_id required".into()))?;
                    let dept = store
                        .archive_department(department_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(dept)?)
                }
                "subtree" => {
                    let department_id = args["department_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("department_id required".into()))?;
                    let list = store
                        .subtree(department_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
                "ancestors" => {
                    let department_id = args["department_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("department_id required".into()))?;
                    let list = store
                        .ancestors(department_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
                "descendants" => {
                    let department_id = args["department_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("department_id required".into()))?;
                    let list = store
                        .descendants(department_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
                _ => Err(OfficeDispatchError::Validation(format!("unknown department action: {action}"))),
            }
        }

        // ── 岗位 + 汇报线 ─────────────────────────────────────────────────────
        ids::POSITION_MANAGE => {
            let store = PositionStore::new(pool, ctx);
            let action = args["action"].as_str().unwrap_or("list");
            match action {
                "create" => {
                    let title = args["title"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("title required".into()))?;
                    let job_family = args["job_family"].as_str();
                    let job_level = args["job_level"].as_str();
                    let rank_order = args["rank_order"].as_i64().unwrap_or(0) as i32;
                    let description = args["description"].as_str();
                    let pos = store
                        .create_position(title, job_family, job_level, rank_order, description)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(pos)?)
                }
                "list" => {
                    let list = store
                        .list_positions()
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
                "set_reporting_line" => {
                    let employee_principal_id = args["employee_principal_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("employee_principal_id required".into()))?;
                    let manager_principal_id = args["manager_principal_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("manager_principal_id required".into()))?;
                    let rel_str = args["relationship"].as_str().unwrap_or("direct");
                    let relationship = ReportingRelationship::parse(rel_str)
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let line = store
                        .set_reporting_line(employee_principal_id, manager_principal_id, relationship)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(line)?)
                }
                _ => Err(OfficeDispatchError::Validation(format!("unknown position action: {action}"))),
            }
        }

        // ── 员工档案 + 异动 ───────────────────────────────────────────────────
        ids::EMPLOYEE_MANAGE => {
            let store = EmployeeStore::new(pool, ctx);
            let action = args["action"].as_str().unwrap_or("get");
            match action {
                "create" => {
                    let principal_id = args["principal_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("principal_id required".into()))?;
                    let employee_number = args["employee_number"].as_str();
                    let department_id = args["department_id"].as_str();
                    let position = args["position"].as_str();
                    // hire_date 可选·字符串格式 YYYY-MM-DD
                    let hire_date = args["hire_date"]
                        .as_str()
                        .map(|s| {
                            chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                                .map_err(|e| OfficeDispatchError::Validation(format!("hire_date: {e}")))
                        })
                        .transpose()?;
                    let emp = store
                        .create_employee(principal_id, employee_number, department_id, position, hire_date)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(emp)?)
                }
                "get" => {
                    let employee_id = args["employee_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("employee_id required".into()))?;
                    let emp = store
                        .get_employee(employee_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(emp)?)
                }
                "list_by_department" => {
                    let department_id = args["department_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("department_id required".into()))?;
                    let list = store
                        .list_by_department(department_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
                "open_lifecycle_change" => {
                    let employee_id = args["employee_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("employee_id required".into()))?;
                    let change_type_str = args["change_type"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("change_type required".into()))?;
                    let change_type = LifecycleChangeType::parse(change_type_str)
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let effective_date_str = args["effective_date"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("effective_date required".into()))?;
                    let effective_date = chrono::NaiveDate::parse_from_str(effective_date_str, "%Y-%m-%d")
                        .map_err(|e| OfficeDispatchError::Validation(format!("effective_date: {e}")))?;
                    let to_department_id = args["to_department_id"].as_str();
                    let to_position = args["to_position"].as_str();
                    let reviewer_principal_id = args["reviewer_principal_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("reviewer_principal_id required".into()))?;
                    let change = store
                        .open_lifecycle_change(
                            employee_id,
                            change_type,
                            effective_date,
                            to_department_id,
                            to_position,
                            reviewer_principal_id,
                        )
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(change)?)
                }
                _ => Err(OfficeDispatchError::Validation(format!("unknown employee action: {action}"))),
            }
        }

        // ── 考勤打卡 / 查询 ───────────────────────────────────────────────────
        ids::ATTENDANCE_RECORD => {
            let store = AttendanceStore::new(pool, ctx);
            let action = args["action"].as_str().unwrap_or("list");
            match action {
                "punch" => {
                    let employee_id = args["employee_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("employee_id required".into()))?;
                    let date_str = args["date"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("date required".into()))?;
                    let date = chrono::NaiveDate::parse_from_str(date_str, "%Y-%m-%d")
                        .map_err(|e| OfficeDispatchError::Validation(format!("date: {e}")))?;
                    // clock_in / clock_out 可选 RFC3339 字符串
                    let clock_in = args["clock_in"]
                        .as_str()
                        .map(|s| {
                            chrono::DateTime::parse_from_rfc3339(s)
                                .map(|dt| dt.with_timezone(&chrono::Utc))
                                .map_err(|e| OfficeDispatchError::Validation(format!("clock_in: {e}")))
                        })
                        .transpose()?;
                    let clock_out = args["clock_out"]
                        .as_str()
                        .map(|s| {
                            chrono::DateTime::parse_from_rfc3339(s)
                                .map(|dt| dt.with_timezone(&chrono::Utc))
                                .map_err(|e| OfficeDispatchError::Validation(format!("clock_out: {e}")))
                        })
                        .transpose()?;
                    let status_str = args["status"].as_str().unwrap_or("normal");
                    let status = AttendanceStatus::parse(status_str)
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let rec = store
                        .punch(employee_id, date, clock_in, clock_out, status)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(rec)?)
                }
                _ => {
                    // 默认 list（区间查询）
                    let employee_id = args["employee_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("employee_id required".into()))?;
                    let from_str = args["from"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("from required".into()))?;
                    let to_str = args["to"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("to required".into()))?;
                    let from = chrono::NaiveDate::parse_from_str(from_str, "%Y-%m-%d")
                        .map_err(|e| OfficeDispatchError::Validation(format!("from: {e}")))?;
                    let to = chrono::NaiveDate::parse_from_str(to_str, "%Y-%m-%d")
                        .map_err(|e| OfficeDispatchError::Validation(format!("to: {e}")))?;
                    let list = store
                        .list_attendance(employee_id, from, to)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
            }
        }

        // ── 请假提交 ──────────────────────────────────────────────────────────
        ids::LEAVE_SUBMIT => {
            let store = AttendanceStore::new(pool, ctx);
            let applicant_principal_id = args["applicant_principal_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("applicant_principal_id required".into()))?;
            let leave_type = args["leave_type"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("leave_type required".into()))?;
            let start_str = args["start_date"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("start_date required".into()))?;
            let end_str = args["end_date"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("end_date required".into()))?;
            let start_date = chrono::NaiveDate::parse_from_str(start_str, "%Y-%m-%d")
                .map_err(|e| OfficeDispatchError::Validation(format!("start_date: {e}")))?;
            let end_date = chrono::NaiveDate::parse_from_str(end_str, "%Y-%m-%d")
                .map_err(|e| OfficeDispatchError::Validation(format!("end_date: {e}")))?;
            let reason = args["reason"].as_str();
            let leave = store
                .submit_leave(applicant_principal_id, leave_type, start_date, end_date, reason)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(leave)?)
        }

        // ── 请假裁决（决议·approval_required·门由 main.rs 第1组管·此处只执行） ──
        ids::LEAVE_DECIDE => {
            let store = AttendanceStore::new(pool, ctx);
            let leave_id = args["leave_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("leave_id required".into()))?;
            let decision_str = args["decision"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("decision required".into()))?;
            let to = LeaveStatus::parse(decision_str)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let approver_principal_id = args["approver_principal_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("approver_principal_id required".into()))?;
            let comment = args["comment"].as_str();
            let leave = store
                .decide_leave(leave_id, to, approver_principal_id, comment)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(leave)?)
        }

        // ── 异动裁决（决议·approval_required·同上） ───────────────────────────
        ids::LIFECYCLE_DECIDE => {
            let store = EmployeeStore::new(pool, ctx);
            let change_id = args["change_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("change_id required".into()))?;
            let decision_str = args["decision"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("decision required".into()))?;
            let to = employee::LifecycleChangeStatus::parse(decision_str)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let comment = args["comment"].as_str();
            let change = store
                .decide_lifecycle_change(change_id, to, comment)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(change)?)
        }

        _ => Err(office_suite_core::OfficeDispatchError::UnknownCapability(cap_id.to_string())),
    }
}
