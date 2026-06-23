//! office-mailbox — AgentOS X 办公套件 · 邮箱申请（mailbox）。
//!
//! 照 office-customerservice 范式建的邮箱申请能力域（单租户·组织号取自
//! [`office_suite_core::InstanceContext`] 实例级常量·删跨租户 WHERE 外壳）：
//!
//! - [`request`]：邮箱申请单（状态机 pending→approved→provisioned/rejected）
//!   + 邮箱域统一错误 [`MailboxError`] + schema 常量 + 申请 / 审批 / 驳回 / 查 / 已开通账号。
//! - [`capability`]：邮箱申请能力注册（agent 自知）。
//!
//! # schema 策略
//! 独立 `mailbox` schema（同内置 PG 进程·与 hr/recruiting/governance/org/office/… 隔离）。
//! store 首启幂等 `ensure_schema`（与 `migrations/0001_mailbox_schema.sql` 一致）。
//!
//! # 按新模型重裁（EOS 退役·邮件语义归 MAIL·诚实标）
//! EOS mailbox = 申请→审批→Mailcow provision。本域重裁：
//! - 申请单 + 审批走 office（本 crate）。
//! - 真 provision 调 MAIL（codex-mail 域·不重造邮件语义）。
//!
//! 🔴 **真 provision 调 MAIL 留 TODO**：`request.approve` 后置 status=approved·实际调 MAIL
//!    provision 端点 = `TODO(MAIL·待 codex-mail 确认 provision 端点)`。骨架先做申请 + 审批状态机·
//!    **不假接 MAIL**；provision 回填入口 [`request::MailboxRequestStore::mark_provisioned`] 预留，
//!    待 codex-mail 确认端点后接线调用（→ provisioned·回填 mail_account_ref）。
//!
//! # 诚实标
//! - 状态机 / 枚举 roundtrip 纯逻辑单测本机 cargo test 即跑；DB 集成测试需 PG（真链验证待宇 Linux）。
//! - sqlx 用运行时查询（非 query! 宏）·离线 cargo check 可过。

pub mod capability;
pub mod request;

pub use capability::{capability_ids, register_mailbox_capabilities};
pub use request::{
    MailboxError, MailboxRequest, MailboxRequestStore, RequestStatus, MAILBOX_SCHEMA,
};

// ── capability dispatch ───────────────────────────────────────────────────────

/// 邮箱申请 capability 路由入口。
///
/// args 结构（各 cap 分开）：
/// - `office.mailbox.request.create`（写）：`{"requester_principal_id":str, "desired_address":str, "purpose"?:str}`
/// - `office.mailbox.request.approve`（写·approval_required）：`{"request_id":str, "approved_by":str}` → approved（🔴 MAIL provision 待对接）。
/// - `office.mailbox.request.reject`（写）：`{"request_id":str, "rejected_by":str}`
/// - `office.mailbox.request.query`（读）：`{"action":"get", "request_id":str}` 或 `{"status"?:str, "limit"?:i64}`
/// - `office.mailbox.account.query`（读）：`{"limit"?:i64}` → 列已开通账号（provisioned）。
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &office_suite_core::InstanceContext,
    backend: &office_suite_core::OfficePgBackend,
) -> Result<serde_json::Value, office_suite_core::OfficeDispatchError> {
    use capability::capability_ids as ids;
    use office_suite_core::OfficeDispatchError;
    use request::{MailboxRequestStore, RequestStatus};

    let pool = backend.pool().clone();
    let store = MailboxRequestStore::new(pool, ctx);

    match cap_id {
        // ── 提申请 ────────────────────────────────────────────────────────────
        ids::REQUEST_CREATE => {
            let requester = args["requester_principal_id"].as_str().ok_or_else(|| {
                OfficeDispatchError::Validation("requester_principal_id required".into())
            })?;
            let desired_address = args["desired_address"].as_str().ok_or_else(|| {
                OfficeDispatchError::Validation("desired_address required".into())
            })?;
            let purpose = args["purpose"].as_str();
            let req = store
                .create_request(requester, desired_address, purpose)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(req)?)
        }

        // ── 批准（approval_required·门由 main.rs 管·此处只执行·MAIL provision 待对接） ──
        ids::REQUEST_APPROVE => {
            let request_id = args["request_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("request_id required".into()))?;
            let approved_by = args["approved_by"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("approved_by required".into()))?;
            let req = store
                .approve(request_id, approved_by)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(req)?)
        }

        // ── 驳回 ──────────────────────────────────────────────────────────────
        ids::REQUEST_REJECT => {
            let request_id = args["request_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("request_id required".into()))?;
            let rejected_by = args["rejected_by"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("rejected_by required".into()))?;
            let req = store
                .reject(request_id, rejected_by)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(req)?)
        }

        // ── 查申请（读·action=get 取单条·否则按状态列） ───────────────────────
        ids::REQUEST_QUERY => {
            let action = args["action"].as_str().unwrap_or("list");
            match action {
                "get" => {
                    let request_id = args["request_id"].as_str().ok_or_else(|| {
                        OfficeDispatchError::Validation("request_id required".into())
                    })?;
                    let req = store
                        .get_request(request_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(req)?)
                }
                _ => {
                    let status = args["status"]
                        .as_str()
                        .map(RequestStatus::parse)
                        .transpose()
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let limit = args["limit"].as_i64().unwrap_or(100);
                    let list = store
                        .list_requests(status, limit)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
            }
        }

        // ── 查已开通账号（读） ────────────────────────────────────────────────
        ids::ACCOUNT_QUERY => {
            let limit = args["limit"].as_i64().unwrap_or(100);
            let list = store
                .list_accounts(limit)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(list)?)
        }

        _ => Err(office_suite_core::OfficeDispatchError::UnknownCapability(
            cap_id.to_string(),
        )),
    }
}
