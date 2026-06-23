//! office-org — AgentOS X 办公套件 · 组织成员（org_directory）。
//!
//! 照 office-asset / office-customerservice 范式建的组织成员能力域（单租户·组织号取自
//! [`office_suite_core::InstanceContext`] 实例级常量·删跨租户 WHERE 外壳）：
//!
//! - [`member`]：组织成员（状态机 active→suspended→removed·类型 human/agent·角色自由文本）
//!   + 组织域统一错误 [`OrgError`] + schema 常量 + CRUD + 检索 + 状态流转。
//! - [`capability`]：组织成员能力注册（agent 自知）。
//!
//! # schema 策略
//! 独立 `org_directory` schema（同内置 PG 进程·与 hr/recruiting/governance/office/… 隔离）。
//! store 首启幂等 `ensure_schema`（与 `migrations/0001_org_directory_schema.sql` 一致）。
//!
//! # 按新模型重裁（EOS 退役·身份类归树根·诚实标）
//! EOS org = 成员 / fleet / agent-credentials / controlled-secrets。本域重裁：
//! - **agent-credentials / controlled-secrets** = 身份类归树根 agent-identity（不在 office）。
//! - **fleet** = 舰队遗产砸。
//! - office 侧只留**最小成员视图** = 组织成员名册（人和 agent 平等·**不持 credentials**）。
//!
//! # 诚实标
//! - 状态机 / 枚举 roundtrip 纯逻辑单测本机 cargo test 即跑；DB 集成测试需 PG（真链验证待宇 Linux）。
//! - sqlx 用运行时查询（非 query! 宏）·离线 cargo check 可过。

pub mod capability;
pub mod member;

pub use capability::{capability_ids, register_org_capabilities};
pub use member::{
    MemberStatus, MemberType, OrgError, OrgMember, OrgMemberStore, ORG_DIRECTORY_SCHEMA,
};

// ── capability dispatch ───────────────────────────────────────────────────────

/// 组织成员 capability 路由入口。
///
/// args 结构（各 cap 分开）：
/// - `office.org.member.add`（写）：`{"principal_id":str, "display_name":str, "member_type"?:"human"|"agent", "role"?:str}`
/// - `office.org.member.update`（写）：`{"member_id":str, "display_name"?:str, "role"?:str, "status"?:"active"|"suspended"|"removed"}`
/// - `office.org.member.remove`（写）：`{"member_id":str}` → removed 终态。
/// - `office.org.member.query`（读）：`{"action":"get", "member_id":str}` 或 `{"keyword"?:str, "limit"?:i64}`
/// - `office.org.member.list`（读）：`{"status"?:"active"|"suspended"|"removed", "limit"?:i64}`
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &office_suite_core::InstanceContext,
    backend: &office_suite_core::OfficePgBackend,
) -> Result<serde_json::Value, office_suite_core::OfficeDispatchError> {
    use capability::capability_ids as ids;
    use member::{MemberStatus, MemberType, OrgMemberStore};
    use office_suite_core::OfficeDispatchError;

    let pool = backend.pool().clone();
    let store = OrgMemberStore::new(pool, ctx);

    match cap_id {
        // ── 加成员 ────────────────────────────────────────────────────────────
        ids::MEMBER_ADD => {
            let principal_id = args["principal_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("principal_id required".into()))?;
            let display_name = args["display_name"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("display_name required".into()))?;
            let member_type = MemberType::parse(args["member_type"].as_str().unwrap_or("human"))
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let role = args["role"].as_str().unwrap_or("member");
            let member = store
                .add_member(principal_id, display_name, member_type, role)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(member)?)
        }

        // ── 更新成员 ──────────────────────────────────────────────────────────
        ids::MEMBER_UPDATE => {
            let member_id = args["member_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("member_id required".into()))?;
            let display_name = args["display_name"].as_str();
            let role = args["role"].as_str();
            let status = args["status"]
                .as_str()
                .map(MemberStatus::parse)
                .transpose()
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let member = store
                .update_member(member_id, display_name, role, status)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(member)?)
        }

        // ── 移除成员 ──────────────────────────────────────────────────────────
        ids::MEMBER_REMOVE => {
            let member_id = args["member_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("member_id required".into()))?;
            let member = store
                .remove_member(member_id)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(member)?)
        }

        // ── 检索成员（读·action=get 取单条·否则 keyword 检索） ────────────────
        ids::MEMBER_QUERY => {
            let action = args["action"].as_str().unwrap_or("query");
            match action {
                "get" => {
                    let member_id = args["member_id"].as_str().ok_or_else(|| {
                        OfficeDispatchError::Validation("member_id required".into())
                    })?;
                    let member = store
                        .get_member(member_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(member)?)
                }
                _ => {
                    let keyword = args["keyword"].as_str();
                    let limit = args["limit"].as_i64().unwrap_or(100);
                    let list = store
                        .query_members(keyword, limit)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
            }
        }

        // ── 列成员（读） ──────────────────────────────────────────────────────
        ids::MEMBER_LIST => {
            let status = args["status"]
                .as_str()
                .map(MemberStatus::parse)
                .transpose()
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let limit = args["limit"].as_i64().unwrap_or(100);
            let list = store
                .list_members(status, limit)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(list)?)
        }

        _ => Err(office_suite_core::OfficeDispatchError::UnknownCapability(
            cap_id.to_string(),
        )),
    }
}
