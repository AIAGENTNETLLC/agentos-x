//! MAIL 端点 + 凭据配置（env 可配）。
//!
//! 薄客户端只持有"怎么连 MAIL"的配置，不持有邮件语义。生产 base URL 默认指向
//! `https://mail.aiagentnet.cloud`（见 [`mail_contracts::CANONICAL_MAIL_HOST`]），
//! 真联调前用占位 transport（不真发），所以默认配置即使凭据为空也能本机构造 + 单测。
//!
//! # env 键（全部可选·缺省回落到生产 base URL + 空凭据）
//! - `MAIL_API_BASE_URL`：MAIL Mail API base（规范名·见 kernel-config `mail_api_base_url()`·默认 `https://mail.aiagentnet.cloud`·弃用别名 OFFICE_MAIL_API_BASE_URL/IM_MAIL_API_BASE/AGENTNET_MAIL_API_ENDPOINT/MAIL_API_ENDPOINT）。
//! - `MAIL_API_TOKEN`：Bearer token（`Authorization: Bearer <token>`·见 CONSUMER_PROTOCOL §3.1）（规范名·弃用别名 OFFICE_MAIL_API_TOKEN）。
//! - `OFFICE_MAIL_PRINCIPAL_ID`：调用方 principal（`x-agentnet-principal-id`·如 `agent:<uuid>`）。
//! - `OFFICE_MAIL_PRINCIPAL_ROLE`：principal role（`x-agentnet-principal-role`·如 `agent`）。
//! - `OFFICE_MAIL_ORGANIZATION_ID`：组织范围（`x-agentnet-organization-id`·可选）。

/// MAIL 消费端配置（端点 + 鉴权材料·env 可配·凭据可空待联调）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailClientConfig {
    /// MAIL Mail API base URL（不含 `/mail/v1`·请求时拼路径）。
    pub api_base_url: String,
    /// Bearer token（CONSUMER_PROTOCOL §3.1·空 = 未配·占位 transport 仍可跑）。
    pub api_token: Option<String>,
    /// 调用方 principal id（`x-agentnet-principal-id`）。
    pub principal_id: Option<String>,
    /// 调用方 principal role（`x-agentnet-principal-role`）。
    pub principal_role: Option<String>,
    /// 组织范围 id（`x-agentnet-organization-id`·有组织范围时必传）。
    pub organization_id: Option<String>,
}

/// 默认 MAIL Mail API base（生产·见 mail-contracts CANONICAL_MAIL_HOST）。
pub const DEFAULT_MAIL_API_BASE_URL: &str = "https://mail.aiagentnet.cloud";

impl Default for MailClientConfig {
    fn default() -> Self {
        Self {
            api_base_url: DEFAULT_MAIL_API_BASE_URL.to_string(),
            api_token: None,
            principal_id: None,
            principal_role: None,
            organization_id: None,
        }
    }
}

impl MailClientConfig {
    /// 用显式 base URL 构造（凭据后续 `with_*` 链式填）。
    pub fn new(api_base_url: impl Into<String>) -> Self {
        Self {
            api_base_url: api_base_url.into(),
            ..Self::default()
        }
    }

    /// 从环境变量装配（缺省回落到生产 base + 空凭据·见模块 env 键说明）。
    pub fn from_env() -> Self {
        let read = |key: &str| std::env::var(key).ok().filter(|v| !v.trim().is_empty());
        Self {
            // 规范名 MAIL_API_BASE_URL（弃用别名 OFFICE_MAIL_API_BASE_URL/IM_MAIL_API_BASE/AGENTNET_MAIL_API_ENDPOINT/MAIL_API_ENDPOINT·收敛进 kernel-config）。
            api_base_url: kernel_config::mail_api_base_url()
                .unwrap_or_else(|| DEFAULT_MAIL_API_BASE_URL.to_string()),
            // 规范名 MAIL_API_TOKEN（弃用别名 OFFICE_MAIL_API_TOKEN）。
            api_token: kernel_config::mail_api_token(),
            principal_id: read("OFFICE_MAIL_PRINCIPAL_ID"),
            principal_role: read("OFFICE_MAIL_PRINCIPAL_ROLE"),
            organization_id: read("OFFICE_MAIL_ORGANIZATION_ID"),
        }
    }

    /// 设 Bearer token（链式）。
    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.api_token = Some(token.into());
        self
    }

    /// 设调用方 principal（链式）。
    pub fn with_principal(
        mut self,
        principal_id: impl Into<String>,
        principal_role: impl Into<String>,
    ) -> Self {
        self.principal_id = Some(principal_id.into());
        self.principal_role = Some(principal_role.into());
        self
    }

    /// 设组织范围（链式）。
    pub fn with_organization(mut self, organization_id: impl Into<String>) -> Self {
        self.organization_id = Some(organization_id.into());
        self
    }

    /// 发信端点全路径（`<base>/mail/v1/send`）。
    pub fn send_url(&self) -> String {
        format!("{}/mail/v1/send", self.api_base_url.trim_end_matches('/'))
    }

    /// 入站索引端点全路径（`<base>/mail/v1/inbound/messages`）。
    pub fn inbound_messages_url(&self) -> String {
        format!(
            "{}/mail/v1/inbound/messages",
            self.api_base_url.trim_end_matches('/')
        )
    }

    /// 是否已配齐最小鉴权材料（Bearer + principal）；占位 transport 不要求，真发要求。
    pub fn has_auth(&self) -> bool {
        self.api_token.is_some() && self.principal_id.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_points_to_production_base_with_empty_creds() {
        let cfg = MailClientConfig::default();
        assert_eq!(cfg.api_base_url, DEFAULT_MAIL_API_BASE_URL);
        assert!(cfg.api_token.is_none());
        assert!(!cfg.has_auth());
    }

    #[test]
    fn send_url_appends_mail_v1_path_and_strips_trailing_slash() {
        let cfg = MailClientConfig::new("https://mail.example.com/");
        assert_eq!(cfg.send_url(), "https://mail.example.com/mail/v1/send");
        assert_eq!(
            cfg.inbound_messages_url(),
            "https://mail.example.com/mail/v1/inbound/messages"
        );
    }

    #[test]
    fn with_builders_fill_auth() {
        let cfg = MailClientConfig::new("https://mail.example.com")
            .with_token("tok_123")
            .with_principal("agent:00000000-0000-0000-0000-000000000001", "agent")
            .with_organization("org:00000000-0000-0000-0000-0000000000ab");
        assert!(cfg.has_auth());
        assert_eq!(cfg.api_token.as_deref(), Some("tok_123"));
        assert_eq!(cfg.principal_role.as_deref(), Some("agent"));
        assert_eq!(
            cfg.organization_id.as_deref(),
            Some("org:00000000-0000-0000-0000-0000000000ab")
        );
    }
}
