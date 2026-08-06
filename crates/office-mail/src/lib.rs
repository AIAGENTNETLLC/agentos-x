//! office-mail — AgentOS X 办公套件 · 企业邮件（薄客户端·消费 MAIL 契约）。
//!
//! # 铁律：MAIL 是唯一邮件路径
//! AgentNet MAIL（`产品线/MAIL`）是唯一合法邮件产品线。本 crate **不迁** EOS `agent_mail`、
//! **不重造**邮件语义（模板目录 / sender role / 发票 PDF / MIME / SMTP 投递全归 MAIL），
//! 只做**薄客户端**：办公套件各模块（审批通知 / 会议邀请 / 系统通知…）要发信时，
//! 选 MAIL 模板 ID + 填模板变量 → 构造 [`mail_contracts::MailSendCommand`] →
//! 经 [`client::MailTransport`] 投到 MAIL Mail API（`POST /mail/v1/send`）/ SMTP Submission。
//!
//! 唯一邮件语义来源 = [`mail_contracts`]：模板 ID、sender role、required_fields、地址、
//! 业务上下文、幂等键全部复用 MAIL 契约类型，本 crate 不重定义。
//!
//! # 模块
//! - [`config`]：MAIL 端点 + 凭据配置（env 可配·`OFFICE_MAIL_API_BASE_URL` 等）。占位默认
//!   指向生产 base URL，真联调前 transport 用占位实现不真发。
//! - [`model`]：发信请求**构建器**（按 [`mail_contracts::MailTemplateId`] 选模板、填变量、
//!   校验 required_fields 齐备 → 产出 `MailSendCommand`）+ 收信/邮箱视图**骨架**
//!   （消费 MAIL 入站索引契约·只读视图模型·不本地存正文）。
//! - [`client`]：发信客户端（[`client::MailTransport`] trait + 占位 [`client::PlaceholderTransport`]
//!   不真发·真实 [`client::ReqwestTransport`] 调 MAIL Mail API·端点凭据可配）。
//! - [`capability`]：邮件能力注册（让 agent 自知"我能发审批通知 / 会议邀请 / 系统通知 + 查邮箱"）。
//!
//! # 诚实标注（桩 / 缺口 / 需真机）
//! - **占位 transport 不真发**：[`client::PlaceholderTransport`] 只回成 mock `message_id`，
//!   用于本机单测与办公链路接线，**不构成真实投递证据**。
//! - **MAIL 真联调后置**：[`client::ReqwestTransport`] 已按 [`CONSUMER_PROTOCOL`] 构造请求 +
//!   鉴权头，但需 MAIL 网关凭据（Bearer / ROOT_AUTH_VERIFY 签名）+ 网络可达，真链验证待
//!   MAIL 侧联调（需 backend / codex-mail 协调凭据）。
//! - **收信骨架**：[`model::InboundMailbox`] / [`model::InboundMessageView`] 是消费 MAIL
//!   `GET /mail/v1/inbound/messages` 的只读视图模型骨架，真实拉取链路（带鉴权调 MAIL）待联调。
//!
//! [`CONSUMER_PROTOCOL`]: https://mail.aiagentnet.cloud (产品线/MAIL/文档/CONSUMER_PROTOCOL.md)

pub mod archive;
pub mod capability;
pub mod client;
pub mod config;
pub mod dispatch;
pub use dispatch::dispatch;
pub mod model;

pub use archive::{MailArchiveStore, MailArchiveError, OutboundArchiveEntry, MAIL_ARCHIVE_SCHEMA};
pub use capability::{capability_ids, register_mail_capabilities};
pub use client::{
    MailClient, MailClientError, MailSendOutcome, MailSendStatus, MailTransport,
    PlaceholderTransport, ReqwestTransport,
};
pub use config::MailClientConfig;
pub use model::{
    InboundMailbox, InboundMessageView, MailSendBuilder, MailSendBuilderError, OfficeMailContext,
};

// 重导出消费方常用的 MAIL 契约类型，避免下游各 office-* 模块各自 use 长路径。
pub use mail_contracts::{
    MailAddress, MailBusinessContext, MailCallerProduct, MailLocale, MailSendCommand,
    MailSenderRole, MailTemplateId, MailTemplateParam,
};
