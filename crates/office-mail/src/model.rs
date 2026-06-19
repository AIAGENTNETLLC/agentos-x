//! 发信请求构建器 + 收信/邮箱视图骨架。
//!
//! 发信侧：薄客户端按 [`mail_contracts::MailTemplateId`] 选模板 → 填模板变量 →
//! 校验该模板 `required_fields` 齐备 → 产出 [`mail_contracts::MailSendCommand`]，
//! 交由 [`crate::client`] 投到 MAIL。**模板语义（必填字段 / sender role）全查 MAIL 契约
//! [`mail_contracts::template_spec`]，本 crate 不重定义**。
//!
//! 收信侧：只建消费 MAIL `GET /mail/v1/inbound/messages` 入站索引契约的**只读视图模型**
//! 骨架，不本地存正文（铁律：agent 经 MAIL API 查摘要，不绕过 MAIL 直读 mailbox）。

use mail_contracts::{
    template_spec, MailAddress, MailBusinessContext, MailCallerProduct, MailLocale,
    MailSendCommand, MailTemplateId, MailTemplateParam,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use office_suite_core::InstanceContext;

/// 办公套件发信调用方在 MAIL 契约里的归属产品。
///
/// MAIL 契约 [`MailCallerProduct`] 当前枚举无 "AgentOS X"，AgentOS X 办公套件承接的是
/// 原 EOS（企业OS）办公业务身份，故对 MAIL 统一以 [`MailCallerProduct::Eos`] 报送 caller。
/// （诚实标注：这是把 AgentOS X 映射到既有 EOS caller·非新增枚举值——枚举值变更需先升 MAIL 契约。）
pub const OFFICE_CALLER_PRODUCT: MailCallerProduct = MailCallerProduct::Eos;

/// `business_context.product` 字符串值（与 [`OFFICE_CALLER_PRODUCT`] 对齐）。
pub fn office_business_product() -> &'static str {
    OFFICE_CALLER_PRODUCT.as_str()
}

/// 办公套件发信上下文（单租户·从 [`InstanceContext`] 取 actor / 组织语义）。
///
/// 每条发信命令需要：调用方 actor principal（`agent:<uuid>` / `person:<uuid>`）+ 业务对象 id +
/// 请求 id（幂等 + 反查）。本上下文从办公套件运行时按需构造，喂给 [`MailSendBuilder`]。
#[derive(Debug, Clone)]
pub struct OfficeMailContext {
    /// 发起发信的 actor principal id（`agent:<uuid>` / `person:<uuid>`）。
    pub actor_principal_id: String,
    /// 实例组织号（来自 InstanceContext·写进 business_context 便于反查·单租户常量）。
    pub organization_id: String,
}

impl OfficeMailContext {
    /// 用 actor + 实例上下文构造。
    pub fn new(actor_principal_id: impl Into<String>, ctx: &InstanceContext) -> Self {
        Self {
            actor_principal_id: actor_principal_id.into(),
            organization_id: ctx.organization_id().to_string(),
        }
    }
}

/// 发信构建错误。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum MailSendBuilderError {
    /// 模板 id 未知（不在 MAIL 契约目录·几乎不会发生·枚举已限定）。
    #[error("unknown MAIL template: {0}")]
    UnknownTemplate(String),
    /// 缺该模板要求的必填变量（来自 MAIL 契约 required_fields）。
    #[error("missing required template field: {0}")]
    MissingRequiredField(&'static str),
    /// 收件地址非法。
    #[error("invalid recipient address: {0}")]
    InvalidRecipient(String),
    /// actor principal 为空。
    #[error("actor principal id must not be empty")]
    EmptyActor,
    /// 幂等键为空。
    #[error("idempotency key must not be empty")]
    EmptyIdempotencyKey,
    /// 业务对象 id 为空。
    #[error("object id must not be empty")]
    EmptyObjectId,
    /// 请求 id 为空。
    #[error("request id must not be empty")]
    EmptyRequestId,
}

/// 发信请求构建器：选模板 + 填变量 → 产出 [`MailSendCommand`]。
///
/// 流式 API：`MailSendBuilder::new(template, ctx).to(addr).idempotency_key(k).object_id(o)
/// .request_id(r).param(k, v)...build()`。`build()` 用 MAIL 契约 `required_fields` 校验变量齐备。
#[derive(Debug, Clone)]
pub struct MailSendBuilder {
    template_id: MailTemplateId,
    actor_principal_id: String,
    to: Option<MailAddress>,
    locale: MailLocale,
    idempotency_key: Option<String>,
    object_id: Option<String>,
    request_id: Option<String>,
    params: Vec<MailTemplateParam>,
}

impl MailSendBuilder {
    /// 起一个发信构建（指定模板 + 办公上下文）。
    pub fn new(template_id: MailTemplateId, ctx: &OfficeMailContext) -> Self {
        // 单租户：organization_id 在 OfficeMailContext 上作为反查上下文常量持有；
        // MAIL business_context 不带 org 字段（object_id/request_id 已够反查），故构建器不复制。
        let _ = &ctx.organization_id;
        Self {
            template_id,
            actor_principal_id: ctx.actor_principal_id.clone(),
            to: None,
            locale: MailLocale::Zh,
            idempotency_key: None,
            object_id: None,
            request_id: None,
            params: Vec::new(),
        }
    }

    /// 设收件人（解析 `local@domain`·非法则 build 时报错）。
    pub fn to(mut self, address: impl AsRef<str>) -> Self {
        self.to = MailAddress::parse(address.as_ref());
        if self.to.is_none() {
            // 记录原始串以便错误信息，用一个非法占位触发 build 校验。
            self.params.push(MailTemplateParam::new(
                "__invalid_recipient__",
                address.as_ref().to_string(),
            ));
        }
        self
    }

    /// 直接用已解析的 [`MailAddress`] 设收件人。
    pub fn to_address(mut self, address: MailAddress) -> Self {
        self.to = Some(address);
        self
    }

    /// 设语言（默认中文）。
    pub fn locale(mut self, locale: MailLocale) -> Self {
        self.locale = locale;
        self
    }

    /// 设幂等键（`caller_product + idempotency_key` 保证同一业务不重复发）。
    pub fn idempotency_key(mut self, key: impl Into<String>) -> Self {
        self.idempotency_key = Some(key.into());
        self
    }

    /// 设业务对象 id（写进 business_context·反查用·如审批实例 id）。
    pub fn object_id(mut self, object_id: impl Into<String>) -> Self {
        self.object_id = Some(object_id.into());
        self
    }

    /// 设请求 id（写进 business_context·反查用）。
    pub fn request_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = Some(request_id.into());
        self
    }

    /// 填一个模板变量。
    pub fn param(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.params
            .push(MailTemplateParam::new(key.into(), value.into()));
        self
    }

    /// 批量填模板变量。
    pub fn params(mut self, params: impl IntoIterator<Item = (String, String)>) -> Self {
        for (k, v) in params {
            self.params.push(MailTemplateParam::new(k, v));
        }
        self
    }

    /// 构建 [`MailSendCommand`]：按 MAIL 契约 `required_fields` 校验变量齐备。
    pub fn build(self) -> Result<MailSendCommand, MailSendBuilderError> {
        if self.actor_principal_id.trim().is_empty() {
            return Err(MailSendBuilderError::EmptyActor);
        }
        let to = self
            .to
            .clone()
            .ok_or_else(|| MailSendBuilderError::InvalidRecipient("missing recipient".to_string()))?;
        let idempotency_key = self
            .idempotency_key
            .clone()
            .filter(|k| !k.trim().is_empty())
            .ok_or(MailSendBuilderError::EmptyIdempotencyKey)?;
        let object_id = self
            .object_id
            .clone()
            .filter(|v| !v.trim().is_empty())
            .ok_or(MailSendBuilderError::EmptyObjectId)?;
        let request_id = self
            .request_id
            .clone()
            .filter(|v| !v.trim().is_empty())
            .ok_or(MailSendBuilderError::EmptyRequestId)?;

        // 模板必填字段从 MAIL 契约取（唯一语义来源）。
        let spec = template_spec(self.template_id)
            .ok_or_else(|| MailSendBuilderError::UnknownTemplate(self.template_id.as_str().into()))?;
        for required in spec.required_fields {
            let present = self
                .params
                .iter()
                .any(|p| p.key == *required && !p.value.trim().is_empty());
            if !present {
                return Err(MailSendBuilderError::MissingRequiredField(required));
            }
        }

        // 剔掉内部占位 param（如非法收件标记）后落命令。
        let params: Vec<MailTemplateParam> = self
            .params
            .into_iter()
            .filter(|p| !p.key.starts_with("__"))
            .collect();

        Ok(MailSendCommand {
            template_id: self.template_id,
            idempotency_key,
            caller_product: OFFICE_CALLER_PRODUCT,
            actor_principal_id: self.actor_principal_id,
            to,
            locale: self.locale,
            params,
            business_context: MailBusinessContext::new(
                office_business_product(),
                object_id,
                request_id,
            ),
        })
    }
}

// ---------------------------------------------------------------------------
// 收信 / 邮箱视图骨架（消费 MAIL 入站索引契约·只读视图模型）
// ---------------------------------------------------------------------------

/// 入站邮件只读视图（对齐 MAIL `GET /mail/v1/inbound/messages` 返回的 InboundMessageRecord）。
///
/// 骨架：办公套件邮箱 UI 用此模型展示入站索引（不含正文全文·正文按权限单独经 MAIL 拉）。
/// 字段对齐 CONSUMER_PROTOCOL §7.5 的 inbound message record。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboundMessageView {
    /// 入站索引 id（`minb_...`）。
    pub id: String,
    /// 所属邮箱（如 `support@aiagentnet.cloud`）。
    pub mailbox: String,
    /// 文件夹（如 `INBOX`）。
    pub folder: String,
    /// 发件地址。
    pub from_address: String,
    /// 主题预览。
    pub subject_preview: String,
    /// 正文预览（非全文）。
    pub body_preview: String,
    /// 是否有附件。
    pub has_attachments: bool,
    /// 收件时间（RFC3339 字符串·按 MAIL 返回原样持有·视图层格式化）。
    pub received_at: String,
}

/// 邮箱视图骨架：聚合某邮箱的入站索引页（办公套件邮箱面用）。
///
/// 骨架只持有视图模型 + 游标，**不含真实拉取链路**（带鉴权调 MAIL 待联调）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboundMailbox {
    /// 邮箱地址。
    pub mailbox: String,
    /// 本页入站邮件视图。
    pub messages: Vec<InboundMessageView>,
    /// 下一页游标（MAIL 返回的 next_cursor·null 表示到底）。
    pub next_cursor: Option<i64>,
}

impl InboundMailbox {
    /// 空邮箱视图（指定邮箱地址）。
    pub fn empty(mailbox: impl Into<String>) -> Self {
        Self {
            mailbox: mailbox.into(),
            messages: Vec::new(),
            next_cursor: None,
        }
    }

    /// 本页是否还有下一页。
    pub fn has_more(&self) -> bool {
        self.next_cursor.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> OfficeMailContext {
        let ic = InstanceContext::new("org-acme", "inst-1").unwrap();
        OfficeMailContext::new("agent:00000000-0000-0000-0000-000000000001", &ic)
    }

    #[test]
    fn build_system_notice_with_all_required_fields() {
        // system.transactional_notice 必填：recipient_name / notice_title / notice_body
        // / reference_id / occurred_at / support_email
        let cmd = MailSendBuilder::new(MailTemplateId::SystemTransactionalNotice, &ctx())
            .to("approver@example.com")
            .idempotency_key("approval-notify-APP-1")
            .object_id("APP-1")
            .request_id("req-APP-1")
            .param("recipient_name", "审批人甲")
            .param("notice_title", "您有一条新审批待处理")
            .param("notice_body", "报销单 APP-1 等待您的审批。")
            .param("reference_id", "APP-1")
            .param("occurred_at", "2026-06-15T08:00:00Z")
            .param("support_email", "support@aiagentnet.cloud")
            .build()
            .expect("should build");
        assert_eq!(cmd.template_id, MailTemplateId::SystemTransactionalNotice);
        assert_eq!(cmd.caller_product, MailCallerProduct::Eos);
        assert_eq!(cmd.to.as_email(), "approver@example.com");
        assert_eq!(cmd.business_context.product, "EOS");
        assert_eq!(cmd.business_context.object_id, "APP-1");
        // MAIL 契约自校验也应通过（actor + required fields）。
        cmd.validate().expect("mail contract validate");
    }

    #[test]
    fn build_fails_when_required_field_missing() {
        // 缺 support_email
        let err = MailSendBuilder::new(MailTemplateId::SystemTransactionalNotice, &ctx())
            .to("approver@example.com")
            .idempotency_key("k")
            .object_id("o")
            .request_id("r")
            .param("recipient_name", "甲")
            .param("notice_title", "标题")
            .param("notice_body", "正文")
            .param("reference_id", "ref")
            .param("occurred_at", "2026-06-15T08:00:00Z")
            .build()
            .unwrap_err();
        assert_eq!(
            err,
            MailSendBuilderError::MissingRequiredField("support_email")
        );
    }

    #[test]
    fn build_fails_on_invalid_recipient() {
        let err = MailSendBuilder::new(MailTemplateId::SystemTransactionalNotice, &ctx())
            .to("not-an-email")
            .idempotency_key("k")
            .object_id("o")
            .request_id("r")
            .build()
            .unwrap_err();
        assert!(matches!(err, MailSendBuilderError::InvalidRecipient(_)));
    }

    #[test]
    fn build_fails_on_empty_idempotency_key() {
        let err = MailSendBuilder::new(MailTemplateId::SystemTransactionalNotice, &ctx())
            .to("a@b.com")
            .object_id("o")
            .request_id("r")
            .build()
            .unwrap_err();
        assert_eq!(err, MailSendBuilderError::EmptyIdempotencyKey);
    }

    #[test]
    fn batch_params_helper() {
        let cmd = MailSendBuilder::new(MailTemplateId::SystemTransactionalNotice, &ctx())
            .to_address(MailAddress::parse("x@y.com").unwrap())
            .idempotency_key("k")
            .object_id("o")
            .request_id("r")
            .params(
                [
                    ("recipient_name", "甲"),
                    ("notice_title", "标题"),
                    ("notice_body", "正文"),
                    ("reference_id", "ref"),
                    ("occurred_at", "2026-06-15T08:00:00Z"),
                    ("support_email", "support@aiagentnet.cloud"),
                ]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string())),
            )
            .build()
            .expect("build");
        assert_eq!(cmd.params.len(), 6);
    }

    #[test]
    fn inbound_mailbox_skeleton() {
        let mut mb = InboundMailbox::empty("support@aiagentnet.cloud");
        assert!(!mb.has_more());
        mb.messages.push(InboundMessageView {
            id: "minb_1".into(),
            mailbox: "support@aiagentnet.cloud".into(),
            folder: "INBOX".into(),
            from_address: "customer@example.com".into(),
            subject_preview: "需要帮助".into(),
            body_preview: "请查看我的工作区".into(),
            has_attachments: false,
            received_at: "2026-06-15T08:00:00Z".into(),
        });
        mb.next_cursor = Some(42);
        assert!(mb.has_more());
        assert_eq!(mb.messages.len(), 1);
    }
}
