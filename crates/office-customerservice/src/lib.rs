//! office-customerservice — AgentOS X 办公套件 · 客服（customerservice）。
//!
//! 照 office-recruiting / office-hr 范式建的客服能力域（单租户·组织号取自
//! [`office_suite_core::InstanceContext`] 实例级常量·删跨租户 WHERE 外壳）：
//!
//! - [`ticket`]：工单（状态机 new→open→pending→resolved→closed·resolved→open 重开·closed 终态）
//!   + 工单消息（inbound/outbound）+ 客服域统一错误 [`CustomerServiceError`] + schema 常量 + SLA 扫描。
//! - [`customer`]：客户档案（upsert / 检索·im_principal_id 软关联）。
//! - [`csat`]：满意度（1-5 分·关联工单）。
//! - [`capability`]：客服能力注册（agent 自知）。
//!
//! # schema 策略
//! 独立 `customerservice` schema（同内置 PG 进程·与 hr/recruiting/office/fapiao/gating/memory 隔离）。
//! 各 store 首启幂等 `ensure_schema`（与 `migrations/0001_customerservice_schema.sql` 一致）。
//!
//! # 知识库边界
//! 客服知识库 **复用 office-docs**（不重造·本 crate 不出知识库能力）。
//!
//! # 🔴 IM 边能力（诚实标·待 M5）
//! - `channel=im` 自动建单：依赖订阅 IM 会话事件——当前骨架只支持**手工**传 channel/source_ref，
//!   不订阅 IM 事件、不自动建单。
//! - `ticket.respond` → IM 发声：当前骨架只落 outbound `ticket_message` 一行（manual 全链），
//!   **不做 IM / email 实际投递**。两处均在代码内 `TODO(IM·M5)` 标记。
//!
//! # 诚实标
//! - 状态机 / 枚举 roundtrip 纯逻辑单测本机 cargo test 即跑；DB 集成测试需 PG（真链验证待宇 Linux）。
//! - sqlx 用运行时查询（非 query! 宏）·离线 cargo check 可过。

pub mod capability;
pub mod csat;
pub mod customer;
pub mod ticket;

pub use capability::{capability_ids, register_customerservice_capabilities};
pub use csat::{Csat, CsatStore};
pub use customer::{Customer, CustomerStore};
pub use ticket::{
    CustomerServiceError, MessageDirection, Ticket, TicketChannel, TicketMessage, TicketPriority,
    TicketStatus, TicketStore, CUSTOMERSERVICE_SCHEMA,
};

// ── capability dispatch ───────────────────────────────────────────────────────

/// 客服 capability 路由入口。
///
/// args 结构（各 cap 分开）：
/// - `office.customerservice.ticket.create`（写）：`{"subject":str, "customer_id"?:str, "channel"?:"im"|"email"|"manual", "priority"?:"low"|"normal"|"high"|"urgent", "source_ref"?:str, "sla_due_at"?:str(RFC3339)}`
/// - `office.customerservice.ticket.assign`（写）：`{"ticket_id":str, "assignee_principal_id":str}`
/// - `office.customerservice.ticket.respond`（写·approval_required）：`{"ticket_id":str, "author_principal_id":str, "body":str}` → 落 outbound 消息（IM 投递待 M5）。
/// - `office.customerservice.ticket.escalate`（写）：`{"ticket_id":str, "priority":"low"|"normal"|"high"|"urgent"}`
/// - `office.customerservice.ticket.close`（写）：`{"ticket_id":str}`
/// - `office.customerservice.ticket.query`（读）：`{"action":"get"|"list"|"messages"|"set_status", "ticket_id"?:str, "status"?:str, "limit"?:i64}`
/// - `office.customerservice.customer.upsert`（写）：`{"customer_id"?:str, "display_name":str, "im_principal_id"?:str, "email"?:str, "phone"?:str, "tags"?:[str], "note"?:str}`
/// - `office.customerservice.customer.query`（读）：`{"keyword"?:str, "limit"?:i64}`（或 `action=get` + customer_id）
/// - `office.customerservice.csat.record`（写）：`{"ticket_id":str, "score":i32(1-5), "comment"?:str}`
/// - `office.customerservice.sla.scan`（读）：`{"limit"?:i64}` → 列逾期未解决工单。
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &office_suite_core::InstanceContext,
    backend: &office_suite_core::OfficePgBackend,
) -> Result<serde_json::Value, office_suite_core::OfficeDispatchError> {
    use capability::capability_ids as ids;
    use csat::CsatStore;
    use customer::CustomerStore;
    use office_suite_core::OfficeDispatchError;
    use ticket::{TicketChannel, TicketPriority, TicketStatus, TicketStore};

    let pool = backend.pool().clone();

    match cap_id {
        // ── 建工单 ────────────────────────────────────────────────────────────
        ids::TICKET_CREATE => {
            let store = TicketStore::new(pool, ctx);
            let subject = args["subject"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("subject required".into()))?;
            let customer_id = args["customer_id"].as_str();
            let channel = TicketChannel::parse(args["channel"].as_str().unwrap_or("manual"))
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let priority = TicketPriority::parse(args["priority"].as_str().unwrap_or("normal"))
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let source_ref = args["source_ref"].as_str();
            let sla_due_at = args["sla_due_at"]
                .as_str()
                .map(|s| {
                    chrono::DateTime::parse_from_rfc3339(s)
                        .map(|dt| dt.with_timezone(&chrono::Utc))
                        .map_err(|e| OfficeDispatchError::Validation(format!("sla_due_at: {e}")))
                })
                .transpose()?;
            let ticket = store
                .create_ticket(subject, customer_id, channel, priority, source_ref, sla_due_at)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(ticket)?)
        }

        // ── 分派工单 ──────────────────────────────────────────────────────────
        ids::TICKET_ASSIGN => {
            let store = TicketStore::new(pool, ctx);
            let ticket_id = args["ticket_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("ticket_id required".into()))?;
            let assignee = args["assignee_principal_id"].as_str().ok_or_else(|| {
                OfficeDispatchError::Validation("assignee_principal_id required".into())
            })?;
            let ticket = store
                .assign(ticket_id, assignee)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(ticket)?)
        }

        // ── 工单响应（approval_required·门由 main.rs 管·此处只执行·IM 投递待 M5） ──
        ids::TICKET_RESPOND => {
            let store = TicketStore::new(pool, ctx);
            let ticket_id = args["ticket_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("ticket_id required".into()))?;
            let author = args["author_principal_id"].as_str().ok_or_else(|| {
                OfficeDispatchError::Validation("author_principal_id required".into())
            })?;
            let body = args["body"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("body required".into()))?;
            let msg = store
                .respond(ticket_id, author, body)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(msg)?)
        }

        // ── 升级工单 ──────────────────────────────────────────────────────────
        ids::TICKET_ESCALATE => {
            let store = TicketStore::new(pool, ctx);
            let ticket_id = args["ticket_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("ticket_id required".into()))?;
            let priority_str = args["priority"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("priority required".into()))?;
            let priority = TicketPriority::parse(priority_str)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let ticket = store
                .escalate(ticket_id, priority)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(ticket)?)
        }

        // ── 关闭工单 ──────────────────────────────────────────────────────────
        ids::TICKET_CLOSE => {
            let store = TicketStore::new(pool, ctx);
            let ticket_id = args["ticket_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("ticket_id required".into()))?;
            let ticket = store
                .close(ticket_id)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(ticket)?)
        }

        // ── 查询工单（读） ────────────────────────────────────────────────────
        ids::TICKET_QUERY => {
            let store = TicketStore::new(pool, ctx);
            let action = args["action"].as_str().unwrap_or("list");
            match action {
                "get" => {
                    let ticket_id = args["ticket_id"].as_str().ok_or_else(|| {
                        OfficeDispatchError::Validation("ticket_id required".into())
                    })?;
                    let ticket = store
                        .get_ticket(ticket_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(ticket)?)
                }
                "messages" => {
                    let ticket_id = args["ticket_id"].as_str().ok_or_else(|| {
                        OfficeDispatchError::Validation("ticket_id required".into())
                    })?;
                    let limit = args["limit"].as_i64().unwrap_or(200);
                    let msgs = store
                        .list_messages(ticket_id, limit)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(msgs)?)
                }
                "set_status" => {
                    let ticket_id = args["ticket_id"].as_str().ok_or_else(|| {
                        OfficeDispatchError::Validation("ticket_id required".into())
                    })?;
                    let status_str = args["status"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("status required".into()))?;
                    let to = TicketStatus::parse(status_str)
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let ticket = store
                        .transition(ticket_id, to)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(ticket)?)
                }
                _ => {
                    let status = args["status"]
                        .as_str()
                        .map(TicketStatus::parse)
                        .transpose()
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let limit = args["limit"].as_i64().unwrap_or(100);
                    let list = store
                        .list_tickets(status, limit)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
            }
        }

        // ── 客户档案 upsert ───────────────────────────────────────────────────
        ids::CUSTOMER_UPSERT => {
            let store = CustomerStore::new(pool, ctx);
            let customer_id = args["customer_id"].as_str();
            let display_name = args["display_name"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("display_name required".into()))?;
            let im_principal_id = args["im_principal_id"].as_str();
            let email = args["email"].as_str();
            let phone = args["phone"].as_str();
            let tags: Vec<String> = args["tags"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let note = args["note"].as_str();
            let cust = store
                .upsert(customer_id, display_name, im_principal_id, email, phone, &tags, note)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(cust)?)
        }

        // ── 查询客户（读） ────────────────────────────────────────────────────
        ids::CUSTOMER_QUERY => {
            let store = CustomerStore::new(pool, ctx);
            let action = args["action"].as_str().unwrap_or("list");
            match action {
                "get" => {
                    let customer_id = args["customer_id"].as_str().ok_or_else(|| {
                        OfficeDispatchError::Validation("customer_id required".into())
                    })?;
                    let cust = store
                        .get_customer(customer_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(cust)?)
                }
                _ => {
                    let keyword = args["keyword"].as_str();
                    let limit = args["limit"].as_i64().unwrap_or(100);
                    let list = store
                        .query(keyword, limit)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
            }
        }

        // ── 记录满意度 ────────────────────────────────────────────────────────
        ids::CSAT_RECORD => {
            let store = CsatStore::new(pool, ctx);
            let ticket_id = args["ticket_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("ticket_id required".into()))?;
            let score = args["score"]
                .as_i64()
                .ok_or_else(|| OfficeDispatchError::Validation("score required".into()))?
                as i32;
            let comment = args["comment"].as_str();
            let csat = store
                .record(ticket_id, score, comment)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(csat)?)
        }

        // ── SLA 扫描（读） ────────────────────────────────────────────────────
        ids::SLA_SCAN => {
            let store = TicketStore::new(pool, ctx);
            let limit = args["limit"].as_i64().unwrap_or(100);
            let list = store
                .scan_sla_breached(chrono::Utc::now(), limit)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(list)?)
        }

        _ => Err(office_suite_core::OfficeDispatchError::UnknownCapability(
            cap_id.to_string(),
        )),
    }
}
