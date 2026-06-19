//! 发信客户端：transport 抽象 + 占位实现 + 真实 reqwest 实现。
//!
//! [`MailClient`] 持有 [`MailClientConfig`] + 一个 [`MailTransport`]，对外只暴露
//! `send(MailSendCommand) -> MailSendOutcome`。transport 分两种：
//! - [`PlaceholderTransport`]：本机/接线用·不真发·回 mock `message_id` + `queued`。
//! - [`ReqwestTransport`]：真发·按 CONSUMER_PROTOCOL §3.1 构造 Bearer + principal 头，
//!   POST `MailSendCommand` 到 `/mail/v1/send`，解析 MAIL 返回的 message_id / status。
//!
//! 铁律：本 crate 不构造 MIME、不连 SMTP、不生成发票 PDF——这些都是 MAIL 的事。
//! transport 只是把 [`MailSendCommand`]（MAIL 契约类型）原样投给 MAIL Mail API。

use async_trait::async_trait;
use mail_contracts::{MailApiError, MailSendCommand};
use serde::Deserialize;
use thiserror::Error;

use crate::config::MailClientConfig;

/// 发信投递状态（对齐 MAIL `/mail/v1/send` 响应 status·CONSUMER_PROTOCOL §5）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailSendStatus {
    /// MAIL 已接收命令，等待 worker 投递。
    Queued,
    /// Mailcow/Postfix 已接受投递。
    Accepted,
    /// 临时失败，worker 按策略重试。
    Deferred,
    /// 永久失败或退信。
    Bounced,
    /// MAIL 返回了未知 status 字符串（前向兼容·原样留存）。
    Unknown,
}

impl MailSendStatus {
    /// 从 MAIL 响应字符串解析。
    pub fn parse(s: &str) -> Self {
        match s {
            "queued" => Self::Queued,
            "accepted" => Self::Accepted,
            "deferred" => Self::Deferred,
            "bounced" => Self::Bounced,
            _ => Self::Unknown,
        }
    }

    /// 稳定字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Accepted => "accepted",
            Self::Deferred => "deferred",
            Self::Bounced => "bounced",
            Self::Unknown => "unknown",
        }
    }
}

/// 发信结果（MAIL 返回的 message_id + status）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailSendOutcome {
    /// MAIL 业务邮件 id（`mail_...`·反查 + 幂等语义）。
    pub message_id: String,
    /// 投递状态。
    pub status: MailSendStatus,
    /// MAIL 标注的事件 kind（如 `mail.outbound.requested`）。
    pub event_kind: Option<String>,
}

/// 客户端错误。
#[derive(Debug, Error)]
pub enum MailClientError {
    /// 命令未通过 MAIL 契约自校验（缺字段 / 无效模板 / 缺 actor 等）。
    #[error("mail command invalid: {0:?}")]
    InvalidCommand(MailApiError),
    /// 缺鉴权材料（真发需 Bearer + principal·见 MailClientConfig::has_auth）。
    #[error("missing MAIL auth material (token + principal required for real send)")]
    MissingAuth,
    /// transport 层错误（网络 / HTTP 非 2xx / 解析失败）。
    #[error("mail transport error: {0}")]
    Transport(String),
}

/// 发信 transport 抽象（占位 / reqwest 各实现一份）。
#[async_trait]
pub trait MailTransport: Send + Sync {
    /// 把已校验的 [`MailSendCommand`] 投给 MAIL，返回投递结果。
    async fn send(
        &self,
        config: &MailClientConfig,
        command: &MailSendCommand,
    ) -> Result<MailSendOutcome, MailClientError>;
}

/// 发信客户端（config + transport）。
pub struct MailClient<T: MailTransport> {
    config: MailClientConfig,
    transport: T,
}

impl<T: MailTransport> MailClient<T> {
    /// 用配置 + transport 构造。
    pub fn new(config: MailClientConfig, transport: T) -> Self {
        Self { config, transport }
    }

    /// 读配置。
    pub fn config(&self) -> &MailClientConfig {
        &self.config
    }

    /// 发一条邮件：先用 MAIL 契约自校验命令，再交 transport 投递。
    pub async fn send(
        &self,
        command: &MailSendCommand,
    ) -> Result<MailSendOutcome, MailClientError> {
        // 用 MAIL 契约自校验（actor principal + required_fields）——唯一语义来源。
        command
            .validate()
            .map_err(MailClientError::InvalidCommand)?;
        self.transport.send(&self.config, command).await
    }
}

/// 占位 transport：不真发·回 mock message_id + queued。
///
/// 用于本机单测与办公链路接线（审批触发发信的代码路径可端到端跑通），
/// **不构成真实投递证据**（真链需 ReqwestTransport + MAIL 联调）。
#[derive(Debug, Clone, Default)]
pub struct PlaceholderTransport {
    /// 可选固定返回的 message_id（不设则按幂等键派生稳定 mock id）。
    pub fixed_message_id: Option<String>,
}

#[async_trait]
impl MailTransport for PlaceholderTransport {
    async fn send(
        &self,
        _config: &MailClientConfig,
        command: &MailSendCommand,
    ) -> Result<MailSendOutcome, MailClientError> {
        let message_id = self.fixed_message_id.clone().unwrap_or_else(|| {
            format!("mail_placeholder_{}", stable_mock_seed(&command.idempotency_key))
        });
        Ok(MailSendOutcome {
            message_id,
            status: MailSendStatus::Queued,
            event_kind: Some("mail.outbound.requested".to_string()),
        })
    }
}

/// 真实 transport：调 MAIL Mail API（`POST /mail/v1/send`）。
///
/// 按 CONSUMER_PROTOCOL §3.1 带 `Authorization: Bearer` + `x-agentnet-principal-id` /
/// `-role` / `-organization-id`，body = `MailSendCommand` JSON。
/// 真链验证待 MAIL 联调（凭据 + 网络可达·需 backend / codex-mail 协调）。
pub struct ReqwestTransport {
    http: reqwest::Client,
}

impl Default for ReqwestTransport {
    fn default() -> Self {
        Self {
            http: reqwest::Client::new(),
        }
    }
}

impl ReqwestTransport {
    /// 用现成 reqwest client 构造（复用连接池）。
    pub fn with_client(http: reqwest::Client) -> Self {
        Self { http }
    }
}

/// MAIL `/mail/v1/send` 响应反序列化结构（只取需要的字段）。
#[derive(Debug, Deserialize)]
struct SendResponseWire {
    message_id: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    event_kind: Option<String>,
}

#[async_trait]
impl MailTransport for ReqwestTransport {
    async fn send(
        &self,
        config: &MailClientConfig,
        command: &MailSendCommand,
    ) -> Result<MailSendOutcome, MailClientError> {
        // 真发要求鉴权材料齐备。
        if !config.has_auth() {
            return Err(MailClientError::MissingAuth);
        }
        let token = config.api_token.as_deref().unwrap_or_default();
        let principal = config.principal_id.as_deref().unwrap_or_default();

        let mut req = self
            .http
            .post(config.send_url())
            .bearer_auth(token)
            .header("x-agentnet-principal-id", principal)
            .json(command);
        if let Some(role) = &config.principal_role {
            req = req.header("x-agentnet-principal-role", role);
        }
        if let Some(org) = &config.organization_id {
            req = req.header("x-agentnet-organization-id", org);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| MailClientError::Transport(e.to_string()))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(MailClientError::Transport(format!(
                "MAIL returned HTTP {status}: {body}"
            )));
        }
        let wire: SendResponseWire = resp
            .json()
            .await
            .map_err(|e| MailClientError::Transport(format!("decode send response: {e}")))?;
        Ok(MailSendOutcome {
            message_id: wire.message_id,
            status: wire
                .status
                .as_deref()
                .map(MailSendStatus::parse)
                .unwrap_or(MailSendStatus::Queued),
            event_kind: wire.event_kind,
        })
    }
}

/// 由幂等键派生稳定 mock seed（占位 transport 用·同键回同 message_id 模拟幂等）。
fn stable_mock_seed(value: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{MailSendBuilder, OfficeMailContext};
    use mail_contracts::MailTemplateId;
    use office_suite_core::InstanceContext;

    fn sample_command() -> MailSendCommand {
        let ic = InstanceContext::new("org-acme", "inst-1").unwrap();
        let ctx = OfficeMailContext::new("agent:00000000-0000-0000-0000-000000000001", &ic);
        MailSendBuilder::new(MailTemplateId::SystemTransactionalNotice, &ctx)
            .to("approver@example.com")
            .idempotency_key("approval-notify-APP-1")
            .object_id("APP-1")
            .request_id("req-APP-1")
            .param("recipient_name", "审批人甲")
            .param("notice_title", "新审批待处理")
            .param("notice_body", "报销单 APP-1 待审批。")
            .param("reference_id", "APP-1")
            .param("occurred_at", "2026-06-15T08:00:00Z")
            .param("support_email", "support@aiagentnet.cloud")
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn placeholder_transport_returns_mock_queued() {
        let client = MailClient::new(
            MailClientConfig::default(),
            PlaceholderTransport::default(),
        );
        let outcome = client.send(&sample_command()).await.expect("send");
        assert_eq!(outcome.status, MailSendStatus::Queued);
        assert!(outcome.message_id.starts_with("mail_placeholder_"));
        // 同幂等键回同 mock id（模拟幂等）。
        let again = client.send(&sample_command()).await.expect("send again");
        assert_eq!(outcome.message_id, again.message_id);
    }

    #[tokio::test]
    async fn placeholder_with_fixed_id() {
        let t = PlaceholderTransport {
            fixed_message_id: Some("mail_fixed_1".into()),
        };
        let client = MailClient::new(MailClientConfig::default(), t);
        let outcome = client.send(&sample_command()).await.unwrap();
        assert_eq!(outcome.message_id, "mail_fixed_1");
    }

    #[tokio::test]
    async fn reqwest_transport_requires_auth() {
        // 默认配置无凭据 → 真 transport 在投递前应报 MissingAuth（不发网络请求）。
        let client = MailClient::new(MailClientConfig::default(), ReqwestTransport::default());
        let err = client.send(&sample_command()).await.unwrap_err();
        assert!(matches!(err, MailClientError::MissingAuth));
    }

    #[test]
    fn send_status_roundtrip() {
        for s in ["queued", "accepted", "deferred", "bounced"] {
            assert_eq!(MailSendStatus::parse(s).as_str(), s);
        }
        assert_eq!(MailSendStatus::parse("weird"), MailSendStatus::Unknown);
    }
}
