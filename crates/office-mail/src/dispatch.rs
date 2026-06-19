//! office-mail dispatch 函数（send_notice / send_meeting_invite / list_inbox / read_message_status）。
//!
//! # 诚实标注
//! - **send_notice / send_meeting_invite**：接 `MailClient<ReqwestTransport>`，从 env 构造配置。
//!   `MAIL_API_TOKEN`（规范名·弃用别名 OFFICE_MAIL_API_TOKEN）+ `OFFICE_MAIL_PRINCIPAL_ID` 未设时返 `Validation`（缺鉴权材料）。
//!   真链路待 MAIL 联调，本机调用 `ReqwestTransport` 会打 `https://mail.aiagentnet.cloud`；
//!   若 MAIL 端未通则返 `Engine`（HTTP 错误）。
//! - **list_inbox**：MAIL 入站索引 API（`GET /mail/v1/inbound/messages`）当前 `client.rs` 无专用方法，
//!   本模块提供骨架 reqwest 调用——返回 `InboundMailbox` 视图。`has_auth` 未满足时返 `Validation`。
//! - **read_message_status**：`GET /mail/v1/messages/{id}` 当前 `client.rs` 无专用方法（只有 send）——
//!   返 `not implemented·需 codex-mail 补 GET 端点`（诚实桩）。
//!
//! # env 键（见 config.rs）
//! - `OFFICE_MAIL_API_BASE_URL`：MAIL Mail API base（默认 `https://mail.aiagentnet.cloud`）
//! - `MAIL_API_TOKEN`：Bearer token（`Authorization: Bearer`）（规范名·弃用别名 OFFICE_MAIL_API_TOKEN）
//! - `OFFICE_MAIL_PRINCIPAL_ID`：调用方 principal（`x-agentnet-principal-id`）
//! - `OFFICE_MAIL_PRINCIPAL_ROLE`：principal role（`x-agentnet-principal-role`）
//! - `OFFICE_MAIL_ORGANIZATION_ID`：组织范围（`x-agentnet-organization-id`）

use serde::Deserialize;

use mail_contracts::MailTemplateId;
use office_suite_core::{InstanceContext, OfficePgBackend, OfficeDispatchError};

use crate::{
    capability::capability_ids,
    client::{MailClient, MailClientError, ReqwestTransport},
    config::MailClientConfig,
    model::{MailSendBuilder, OfficeMailContext},
};

// ── 入参 struct ───────────────────────────────────────────────────────

/// send_notice 入参（发系统/审批通知）。
#[derive(Debug, Deserialize)]
struct SendNoticeArgs {
    /// 收件人邮箱（`local@domain`）。
    to: String,
    /// MAIL 模板 id（字符串，如 `system.transactional_notice`）。
    template_id: String,
    /// 幂等键（`caller_product + key` 保证不重复发）。
    idempotency_key: String,
    /// 业务对象 id（审批实例 id / 通知关联 id 等）。
    object_id: String,
    /// 请求 id（反查用）。
    request_id: String,
    /// 模板变量（key-value 列表）。
    #[serde(default)]
    params: Vec<crate::MailTemplateParam>,
    /// 发送人 principal id（`agent:<uuid>` / `person:<uuid>`）。
    actor_principal_id: String,
}

/// send_meeting_invite 入参。
#[derive(Debug, Deserialize)]
struct SendMeetingInviteArgs {
    to: String,
    idempotency_key: String,
    object_id: String,
    request_id: String,
    #[serde(default)]
    params: Vec<crate::MailTemplateParam>,
    actor_principal_id: String,
}

/// list_inbox 入参。
#[derive(Debug, Deserialize)]
struct ListInboxArgs {
    /// 要查询的邮箱地址。
    mailbox: String,
    /// 分页游标（可选）。
    #[serde(default)]
    cursor: Option<i64>,
    /// 每页最多条数（默认 20）。
    #[serde(default)]
    limit: Option<u32>,
}

/// read_message_status 入参。
#[derive(Debug, Deserialize)]
struct ReadMessageStatusArgs {
    /// MAIL 业务邮件 id（`mail_...`）。
    message_id: String,
}

// ── 主 dispatch 函数 ─────────────────────────────────────────────────

/// office-mail 统一 dispatch 入口。
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    // office-mail 无本地 PG 操作，backend 仅占签名位。
    let _ = backend;
    match cap_id {
        capability_ids::SEND_NOTICE => send_notice(args, ctx).await,
        capability_ids::SEND_MEETING_INVITE => send_meeting_invite(args, ctx).await,
        capability_ids::LIST_INBOX => list_inbox(args, ctx).await,
        capability_ids::READ_MESSAGE_STATUS => read_message_status(args, ctx).await,
        _ => Err(OfficeDispatchError::UnknownCapability(cap_id.to_string())),
    }
}

// ── 辅助：构造 MailClient（从 env）+ 校验鉴权材料 ─────────────────────

fn build_client() -> Result<MailClient<ReqwestTransport>, OfficeDispatchError> {
    let cfg = MailClientConfig::from_env();
    if !cfg.has_auth() {
        return Err(OfficeDispatchError::Validation(
            "MAIL 鉴权材料未配（需设 MAIL_API_TOKEN + OFFICE_MAIL_PRINCIPAL_ID）".to_string(),
        ));
    }
    Ok(MailClient::new(cfg, ReqwestTransport::default()))
}

fn map_mail_err(e: MailClientError) -> OfficeDispatchError {
    match e {
        MailClientError::InvalidCommand(api_err) => {
            OfficeDispatchError::Validation(format!("MAIL 命令校验失败：{api_err:?}"))
        }
        MailClientError::MissingAuth => OfficeDispatchError::Validation(
            "MAIL 鉴权材料缺失（Bearer token + principal）".to_string(),
        ),
        MailClientError::Transport(msg) => {
            OfficeDispatchError::Engine(format!("MAIL 传输错误：{msg}"))
        }
    }
}

/// 解析模板 id 字符串（只暴露 office 套件场景用的模板）。
fn parse_template_id(s: &str) -> Result<MailTemplateId, OfficeDispatchError> {
    match s {
        "system.transactional_notice" => Ok(MailTemplateId::SystemTransactionalNotice),
        "billing.invoice_ready" => Ok(MailTemplateId::BillingInvoiceReady),
        "support.case_acknowledged" => Ok(MailTemplateId::SupportCaseAcknowledged),
        other => Err(OfficeDispatchError::Validation(format!(
            "未知 MAIL 模板 id：{other}（office-mail 可用：\
             system.transactional_notice / billing.invoice_ready / support.case_acknowledged）"
        ))),
    }
}

// ── 四能力实现 ─────────────────────────────────────────────────────────

/// send_notice：发系统/审批通知邮件。
async fn send_notice(
    args: serde_json::Value,
    ctx: &InstanceContext,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: SendNoticeArgs = serde_json::from_value(args)?;
    let client = build_client()?;
    let template_id = parse_template_id(&a.template_id)?;
    let mail_ctx = OfficeMailContext {
        actor_principal_id: a.actor_principal_id,
        organization_id: ctx.organization_id().to_string(),
    };
    let mut builder = MailSendBuilder::new(template_id, &mail_ctx)
        .to(&a.to)
        .idempotency_key(a.idempotency_key)
        .object_id(a.object_id)
        .request_id(a.request_id);
    for p in a.params {
        builder = builder.param(p.key, p.value);
    }
    let cmd = builder.build().map_err(|e| {
        OfficeDispatchError::Validation(format!("发信命令构建失败：{e}"))
    })?;
    let outcome = client.send(&cmd).await.map_err(map_mail_err)?;
    Ok(serde_json::json!({
        "message_id": outcome.message_id,
        "status": outcome.status.as_str(),
        "event_kind": outcome.event_kind,
    }))
}

/// send_meeting_invite：发会议邀请邮件（使用 `meeting.calendar_invite` 模板）。
async fn send_meeting_invite(
    args: serde_json::Value,
    ctx: &InstanceContext,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: SendMeetingInviteArgs = serde_json::from_value(args)?;
    let client = build_client()?;
    let mail_ctx = OfficeMailContext {
        actor_principal_id: a.actor_principal_id,
        organization_id: ctx.organization_id().to_string(),
    };
    // 🚧 MAIL 契约暂无 MeetingCalendarInvite 模板（MailTemplateId 无此变体）；
    // 当前使用 SystemTransactionalNotice 作为会议邀请通知通道。
    // 后续待 codex-mail 新增 MeetingCalendarInvite 模板后更换。
    let mut builder = MailSendBuilder::new(MailTemplateId::SystemTransactionalNotice, &mail_ctx)
        .to(&a.to)
        .idempotency_key(a.idempotency_key)
        .object_id(a.object_id)
        .request_id(a.request_id);
    for p in a.params {
        builder = builder.param(p.key, p.value);
    }
    let cmd = builder.build().map_err(|e| {
        OfficeDispatchError::Validation(format!("会议邀请命令构建失败：{e}"))
    })?;
    let outcome = client.send(&cmd).await.map_err(map_mail_err)?;
    Ok(serde_json::json!({
        "message_id": outcome.message_id,
        "status": outcome.status.as_str(),
        "event_kind": outcome.event_kind,
    }))
}

/// list_inbox：查邮箱入站索引（GET /mail/v1/inbound/messages）。
///
/// 当前 `client.rs` 没有专用的 list_inbox 方法，此处用 reqwest 直调 MAIL 端点。
async fn list_inbox(
    args: serde_json::Value,
    _ctx: &InstanceContext,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: ListInboxArgs = serde_json::from_value(args)?;
    let cfg = MailClientConfig::from_env();
    if !cfg.has_auth() {
        return Err(OfficeDispatchError::Validation(
            "MAIL 鉴权材料未配（需设 MAIL_API_TOKEN + OFFICE_MAIL_PRINCIPAL_ID）".to_string(),
        ));
    }
    let token = cfg.api_token.as_deref().unwrap_or_default();
    let principal = cfg.principal_id.as_deref().unwrap_or_default();
    let limit = a.limit.unwrap_or(20);

    // 构造查询 URL（`/mail/v1/inbound/messages?mailbox=&limit=&cursor=`）。
    let mut url = format!("{}&mailbox={}&limit={}", cfg.inbound_messages_url(), a.mailbox, limit);
    if let Some(cursor) = a.cursor {
        url.push_str(&format!("&cursor={}", cursor));
    }

    let http = reqwest::Client::new();
    let mut req = http
        .get(&url)
        .bearer_auth(token)
        .header("x-agentnet-principal-id", principal);
    if let Some(role) = &cfg.principal_role {
        req = req.header("x-agentnet-principal-role", role.as_str());
    }
    if let Some(org) = &cfg.organization_id {
        req = req.header("x-agentnet-organization-id", org.as_str());
    }
    let resp = req
        .send()
        .await
        .map_err(|e| OfficeDispatchError::Engine(format!("MAIL 入站索引请求失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(OfficeDispatchError::Engine(format!(
            "MAIL 返回 HTTP {status}：{body}"
        )));
    }
    // 直接将 MAIL 返回的 JSON 透传给调用方（视图已符合 InboundMailbox 形状）。
    let raw: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| OfficeDispatchError::Engine(format!("解析 MAIL 入站索引响应失败：{e}")))?;
    // 补上 mailbox 字段以明确归属（MAIL 响应可能省略）。
    let mailbox_str = a.mailbox.clone();
    let mut result = raw;
    if result.get("mailbox").is_none() {
        result["mailbox"] = serde_json::Value::String(mailbox_str);
    }
    Ok(result)
}

/// read_message_status：查出站邮件状态。
///
/// 🚧 not implemented：`client.rs` 仅有 `send`，无 GET message 方法。
/// 需 codex-mail 在 MAIL API 补 `GET /mail/v1/messages/{id}` + 在此处
/// 接 client 方法后，此桩可替换为真实实现。
async fn read_message_status(
    args: serde_json::Value,
    _ctx: &InstanceContext,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: ReadMessageStatusArgs = serde_json::from_value(args)?;
    // 诚实返回 not implemented，不假装接上。
    Err(OfficeDispatchError::Engine(format!(
        "read_message_status not implemented：\
         MAIL GET /mail/v1/messages/{} 端点及 client 方法待 codex-mail 补充后再接线。\
         （message_id={} 已接收·待接线）",
        a.message_id, a.message_id
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_ctx() -> InstanceContext {
        InstanceContext::new("org-test", "inst-1").unwrap()
    }

    fn make_backend() -> OfficePgBackend {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
            .expect("lazy pool");
        OfficePgBackend::from_pool(pool)
    }

    #[tokio::test]
    async fn unknown_capability_returns_error() {
        let ctx = make_ctx();
        let backend = make_backend();
        let err = dispatch("office.mail.bogus", json!({}), &ctx, &backend)
            .await
            .unwrap_err();
        assert!(matches!(err, OfficeDispatchError::UnknownCapability(_)));
    }

    #[tokio::test]
    async fn send_notice_without_auth_returns_validation() {
        // env 未设 MAIL_API_TOKEN（规范名）→ Validation。
        std::env::remove_var("MAIL_API_TOKEN");
        std::env::remove_var("OFFICE_MAIL_PRINCIPAL_ID");
        let ctx = make_ctx();
        let backend = make_backend();
        let err = dispatch(
            capability_ids::SEND_NOTICE,
            json!({
                "to": "a@b.com",
                "template_id": "system.transactional_notice",
                "idempotency_key": "k",
                "object_id": "o",
                "request_id": "r",
                "actor_principal_id": "agent:00000000-0000-0000-0000-000000000001",
            }),
            &ctx,
            &backend,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, OfficeDispatchError::Validation(_)));
    }

    #[tokio::test]
    async fn read_message_status_returns_not_implemented() {
        let ctx = make_ctx();
        let backend = make_backend();
        let err = dispatch(
            capability_ids::READ_MESSAGE_STATUS,
            json!({ "message_id": "mail_abc123" }),
            &ctx,
            &backend,
        )
        .await
        .unwrap_err();
        // 诚实桩：Engine("not implemented...")
        assert!(matches!(err, OfficeDispatchError::Engine(_)));
        if let OfficeDispatchError::Engine(msg) = err {
            assert!(msg.contains("not implemented"), "msg={msg}");
        }
    }

    #[tokio::test]
    async fn parse_template_id_rejects_unknown() {
        let err = parse_template_id("bogus.template").unwrap_err();
        assert!(matches!(err, OfficeDispatchError::Validation(_)));
    }
}
