//! office-governance — AgentOS X 办公套件 · 治理审计（governance）。
//!
//! 照 office-customerservice / office-asset 范式建的治理能力域（单租户·组织号取自
//! [`office_suite_core::InstanceContext`] 实例级常量·删跨租户 WHERE 外壳）：
//!
//! - [`governance`]：审计事件（只追加）+ 合规记录（状态机 open→reviewing→passed/failed）
//!   + 治理策略（key→value JSONB·upsert）+ 治理域统一错误 [`GovernanceError`] + schema 常量。
//! - [`capability`]：治理能力注册（agent 自知）。
//!
//! # schema 策略
//! 独立 `governance` schema（同内置 PG 进程·与 hr/recruiting/customerservice/asset/office/… 隔离）。
//! store 首启幂等 `ensure_schema`（与 `migrations/0001_governance_schema.sql` 一致）。
//!
//! # 按新模型重裁（EOS 退役·诚实标）
//! EOS governance = audit / 合规 / 设备 / license 激活 / deployment-fleet。本域重裁：
//! - **license 激活**已在 office gating（不重做·不在本域）。
//! - **device / deployment-fleet 砸**（EOS 舰队遗产·订阅/个人电脑不需）。
//! - 真需 = **审计 + 合规记录 + 治理策略**。
//!
//! # 诚实标
//! - 状态机 / 枚举 roundtrip 纯逻辑单测本机 cargo test 即跑；DB 集成测试需 PG（真链验证待宇 Linux）。
//! - sqlx 用运行时查询（非 query! 宏）·离线 cargo check 可过。

pub mod capability;
pub mod governance;

pub use capability::{capability_ids, register_governance_capabilities};
pub use governance::{
    AuditEvent, ComplianceRecord, ComplianceStatus, GovernanceError, GovernancePolicy,
    GovernanceStore, GOVERNANCE_SCHEMA,
};

// ── capability dispatch ───────────────────────────────────────────────────────

/// 治理 capability 路由入口。
///
/// args 结构（各 cap 分开）：
/// - `office.governance.audit.record`（写）：`{"actor_principal_id":str, "action":str, "resource_type"?:str, "resource_id"?:str, "detail"?:obj}`
/// - `office.governance.audit.query`（读）：`{"actor_principal_id"?:str, "action"?:str, "limit"?:i64}`
/// - `office.governance.compliance.record`（写）：`{"category":str, "detail"?:obj}` → 起 open。
/// - `office.governance.compliance.query`（读）：`{"action":"get"|"list"|"set_status", "record_id"?:str, "status"?:str, "reviewed_by"?:str, "limit"?:i64}`
/// - `office.governance.policy.set`（写·approval_required）：`{"key":str, "value"?:any, "updated_by"?:str}`
/// - `office.governance.policy.query`（读）：`{"key"?:str, "limit"?:i64}`
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &office_suite_core::InstanceContext,
    backend: &office_suite_core::OfficePgBackend,
) -> Result<serde_json::Value, office_suite_core::OfficeDispatchError> {
    use capability::capability_ids as ids;
    use governance::{ComplianceStatus, GovernanceStore};
    use office_suite_core::OfficeDispatchError;

    let pool = backend.pool().clone();
    let store = GovernanceStore::new(pool, ctx);

    match cap_id {
        // ── 记审计事件 ────────────────────────────────────────────────────────
        ids::AUDIT_RECORD => {
            let actor = args["actor_principal_id"].as_str().ok_or_else(|| {
                OfficeDispatchError::Validation("actor_principal_id required".into())
            })?;
            let action = args["action"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("action required".into()))?;
            let resource_type = args["resource_type"].as_str();
            let resource_id = args["resource_id"].as_str();
            let detail = args
                .get("detail")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            let ev = store
                .record_audit(actor, action, resource_type, resource_id, &detail)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(ev)?)
        }

        // ── 查审计事件（读） ──────────────────────────────────────────────────
        ids::AUDIT_QUERY => {
            let actor = args["actor_principal_id"].as_str();
            let action = args["action"].as_str();
            let limit = args["limit"].as_i64().unwrap_or(100);
            let list = store
                .query_audit(actor, action, limit)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(list)?)
        }

        // ── 建合规记录 ────────────────────────────────────────────────────────
        ids::COMPLIANCE_RECORD => {
            let category = args["category"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("category required".into()))?;
            let detail = args
                .get("detail")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            let rec = store
                .create_compliance(category, &detail)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(rec)?)
        }

        // ── 查合规记录（读·含状态流转 set_status） ────────────────────────────
        ids::COMPLIANCE_QUERY => {
            let action = args["action"].as_str().unwrap_or("list");
            match action {
                "get" => {
                    let record_id = args["record_id"].as_str().ok_or_else(|| {
                        OfficeDispatchError::Validation("record_id required".into())
                    })?;
                    let rec = store
                        .get_compliance(record_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(rec)?)
                }
                "set_status" => {
                    let record_id = args["record_id"].as_str().ok_or_else(|| {
                        OfficeDispatchError::Validation("record_id required".into())
                    })?;
                    let status_str = args["status"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("status required".into()))?;
                    let to = ComplianceStatus::parse(status_str)
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let reviewed_by = args["reviewed_by"].as_str();
                    let rec = store
                        .transition_compliance(record_id, to, reviewed_by)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(rec)?)
                }
                _ => {
                    let status = args["status"]
                        .as_str()
                        .map(ComplianceStatus::parse)
                        .transpose()
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let limit = args["limit"].as_i64().unwrap_or(100);
                    let list = store
                        .list_compliance(status, limit)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
            }
        }

        // ── 设治理策略（approval_required·门由 main.rs 管·此处只执行） ─────────
        ids::POLICY_SET => {
            let key = args["key"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("key required".into()))?;
            let value = args
                .get("value")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            let updated_by = args["updated_by"].as_str();
            let policy = store
                .set_policy(key, &value, updated_by)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(policy)?)
        }

        // ── 查治理策略（读） ──────────────────────────────────────────────────
        ids::POLICY_QUERY => {
            let key = args["key"].as_str();
            let limit = args["limit"].as_i64().unwrap_or(100);
            let list = store
                .list_policies(key, limit)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(list)?)
        }

        _ => Err(office_suite_core::OfficeDispatchError::UnknownCapability(
            cap_id.to_string(),
        )),
    }
}
