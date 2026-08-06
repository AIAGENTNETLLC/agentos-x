//! office-mail dispatch：发信 + 本地档案（L0 主链 B）。

use serde::Deserialize;

use mail_contracts::MailTemplateId;
use office_suite_core::{InstanceContext, OfficeDispatchError, OfficePgBackend};

use crate::{
    archive::MailArchiveStore,
    capability::capability_ids,
    client::{MailClient, ReqwestTransport},
    config::MailClientConfig,
    model::{MailSendBuilder, OfficeMailContext},
};

#[derive(Debug, Deserialize)]
struct SendNoticeArgs {
    to: String,
    template_id: String,
    idempotency_key: String,
    object_id: String,
    request_id: String,
    #[serde(default)]
    params: Vec<crate::MailTemplateParam>,
    actor_principal_id: String,
    /// true = 仅本地档案，不调 MAIL
    #[serde(default)]
    local_only: bool,
}

#[derive(Debug, Deserialize)]
struct SendMeetingInviteArgs {
    to: String,
    idempotency_key: String,
    object_id: String,
    request_id: String,
    #[serde(default)]
    params: Vec<crate::MailTemplateParam>,
    actor_principal_id: String,
    #[serde(default)]
    local_only: bool,
}

#[derive(Debug, Deserialize)]
struct ListInboxArgs {
    mailbox: String,
    #[serde(default)]
    cursor: Option<i64>,
    #[serde(default)]
    limit: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct ReadMessageStatusArgs {
    message_id: String,
}

pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    match cap_id {
        capability_ids::SEND_NOTICE => send_notice(args, ctx, backend).await,
        capability_ids::SEND_MEETING_INVITE => send_meeting_invite(args, ctx, backend).await,
        capability_ids::LIST_INBOX => list_inbox(args, ctx, backend).await,
        capability_ids::READ_MESSAGE_STATUS => read_message_status(args, ctx, backend).await,
        _ => Err(OfficeDispatchError::UnknownCapability(cap_id.to_string())),
    }
}

fn parse_template_id(s: &str) -> Result<MailTemplateId, OfficeDispatchError> {
    match s {
        "system.transactional_notice" => Ok(MailTemplateId::SystemTransactionalNotice),
        "billing.invoice_ready" => Ok(MailTemplateId::BillingInvoiceReady),
        "support.case_acknowledged" => Ok(MailTemplateId::SupportCaseAcknowledged),
        other => Err(OfficeDispatchError::Validation(format!(
            "未知 MAIL 模板 id：{other}"
        ))),
    }
}

async fn archive_store(
    backend: &OfficePgBackend,
    ctx: &InstanceContext,
) -> Result<MailArchiveStore, OfficeDispatchError> {
    let store = MailArchiveStore::new(backend.pool().clone(), ctx);
    store
        .ensure_schema()
        .await
        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
    Ok(store)
}

async fn send_notice(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: SendNoticeArgs = serde_json::from_value(args)?;
    let template_id = parse_template_id(&a.template_id)?;
    let archive = archive_store(backend, ctx).await?;

    let cfg = MailClientConfig::from_env();
    let try_remote = !a.local_only && cfg.has_auth();

    if try_remote {
        let client = MailClient::new(cfg, ReqwestTransport::default());
        let mail_ctx = OfficeMailContext {
            actor_principal_id: a.actor_principal_id.clone(),
            organization_id: ctx.organization_id().to_string(),
        };
        let mut builder = MailSendBuilder::new(template_id, &mail_ctx)
            .to(&a.to)
            .idempotency_key(a.idempotency_key.clone())
            .object_id(a.object_id.clone())
            .request_id(a.request_id.clone());
        for p in a.params {
            builder = builder.param(p.key, p.value);
        }
        match builder.build() {
            Ok(cmd) => match client.send(&cmd).await {
                Ok(outcome) => {
                    let entry = archive
                        .record_outbound(
                            &a.to,
                            &a.template_id,
                            &a.idempotency_key,
                            Some(&a.object_id),
                            outcome.status.as_str(),
                            "remote",
                            Some(outcome.message_id.clone()),
                        )
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    return Ok(serde_json::json!({
                        "message_id": entry.message_id,
                        "status": entry.status,
                        "delivery": "remote",
                        "archived": true,
                    }));
                }
                Err(e) => {
                    tracing::warn!("MAIL remote send failed, fall back local: {e}");
                }
            },
            Err(e) => {
                return Err(OfficeDispatchError::Validation(format!("发信命令构建失败：{e}")));
            }
        }
    }

    // 本地档案闭环（无 MAIL 凭据或远端失败）
    let entry = archive
        .record_outbound(
            &a.to,
            &a.template_id,
            &a.idempotency_key,
            Some(&a.object_id),
            "queued_local",
            "local",
            None,
        )
        .await
        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
    Ok(serde_json::json!({
        "message_id": entry.message_id,
        "status": entry.status,
        "delivery": "local",
        "archived": true,
        "note": "本地办公邮件档案已落库；远端 MAIL 未配或失败时仍可追溯",
    }))
}

async fn send_meeting_invite(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    // 复用 notice 通道 + 固定模板
    let a: SendMeetingInviteArgs = serde_json::from_value(args)?;
    let notice = serde_json::json!({
        "to": a.to,
        "template_id": "system.transactional_notice",
        "idempotency_key": a.idempotency_key,
        "object_id": a.object_id,
        "request_id": a.request_id,
        "params": a.params,
        "actor_principal_id": a.actor_principal_id,
        "local_only": a.local_only,
    });
    send_notice(notice, ctx, backend).await
}

async fn list_inbox(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: ListInboxArgs = serde_json::from_value(args)?;
    // mailbox=local 或 archive → 本地档案
    if a.mailbox == "local" || a.mailbox == "archive" || a.mailbox.starts_with("local:") {
        let archive = archive_store(backend, ctx).await?;
        let list = archive
            .list_recent(a.limit.unwrap_or(20) as i64)
            .await
            .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
        return Ok(serde_json::json!({
            "mailbox": a.mailbox,
            "source": "local_archive",
            "messages": list,
            "count": list.len(),
        }));
    }

    let cfg = MailClientConfig::from_env();
    if !cfg.has_auth() {
        // 无凭据：退回本地档案
        let archive = archive_store(backend, ctx).await?;
        let list = archive
            .list_recent(a.limit.unwrap_or(20) as i64)
            .await
            .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
        return Ok(serde_json::json!({
            "mailbox": a.mailbox,
            "source": "local_archive_fallback",
            "messages": list,
            "count": list.len(),
            "note": "MAIL 未配鉴权·返回本地出站档案",
        }));
    }
    let token = cfg.api_token.as_deref().unwrap_or_default();
    let principal = cfg.principal_id.as_deref().unwrap_or_default();
    let limit = a.limit.unwrap_or(20);
    let mut url = format!(
        "{}&mailbox={}&limit={}",
        cfg.inbound_messages_url(),
        a.mailbox,
        limit
    );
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
        req = req.header("x-agentnet-org-no", org.as_str());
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
    let raw: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| OfficeDispatchError::Engine(format!("解析 MAIL 入站索引响应失败：{e}")))?;
    let mut result = raw;
    if result.get("mailbox").is_none() {
        result["mailbox"] = serde_json::Value::String(a.mailbox);
    }
    Ok(result)
}

async fn read_message_status(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: ReadMessageStatusArgs = serde_json::from_value(args)?;
    let archive = archive_store(backend, ctx).await?;
    match archive.get_status(&a.message_id).await {
        Ok(entry) => Ok(serde_json::json!({
            "message_id": entry.message_id,
            "status": entry.status,
            "delivery": entry.delivery,
            "to": entry.to_addr,
            "template_id": entry.template_id,
            "source": "local_archive",
            "created_at": entry.created_at,
        })),
        Err(_) => Err(OfficeDispatchError::Store(format!(
            "message_id {} 在本地档案未找到（远端 MAIL GET 未接线·仅支持本机档案）",
            a.message_id
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn unknown_cap() {
        let ctx = InstanceContext::new("o", "i").unwrap();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect_lazy("postgres://u:p@127.0.0.1:1/db")
            .unwrap();
        let backend = OfficePgBackend::from_pool(pool);
        let err = dispatch("office.mail.x", json!({}), &ctx, &backend)
            .await
            .unwrap_err();
        assert!(matches!(err, OfficeDispatchError::UnknownCapability(_)));
    }
}
