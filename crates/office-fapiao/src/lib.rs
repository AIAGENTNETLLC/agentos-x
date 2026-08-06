//! office-fapiao — AgentOS X 办公套件 · 财税三能力（批次3 A-5/6/7）。
//!
//! L1 适配 fa-piao.com（单服务商·复用 connector_host 范式·端点+凭据可配 env·占位待商务签约）+
//! 三个结果级意图能力（带护栏·非 CRUD 透传）：
//!
//! - **invoice.issue**（开蓝票·A-5）：超阈值 / 新购方 / 特殊票种 → 人工确认门。
//! - **invoice.receive**（收票·A-6）：查验 → 入账 → 勾选认证·异常票/金额不符不自动。
//! - **invoice.credit_note**（红冲·A-7）：红字确认单·**强制人工审批**（极高风险·接 T0 风险门思路）。
//!
//! 发票数据落 [`office_ledger`] 的 `fapiao` schema（复用 Wave3 票据库），fa-piao 真联调标后置需商务签约。
//!
//! # 模块
//! - [`connector`]：fa-piao L1 适配（config + transport trait + 占位实现·真接入待签约）。
//! - [`capability`]：三能力风险门（[`RiskGate`] / [`GateDecision`]）+ 能力目录注册。
//! - [`service`]：三能力编排（护栏 → 落库 → 调 fa-piao → 状态机·绑 office-ledger）。
//! - [`dispatch`]：统一 dispatch 入口（供 office-suite-api 路由）。

pub mod capability;
pub mod connector;
pub mod dispatch;
pub use dispatch::dispatch;
pub mod service;

pub use capability::{
    capability_ids, register_fapiao_capabilities, GateDecision, RiskGate, RiskLevel,
};
pub use connector::{
    ConnectorError, FapiaoConnectorConfig, FapiaoIssueReceipt, FapiaoIssueRequest, FapiaoTransport,
    FapiaoVerifyResult, PlaceholderTransport,
};
pub use service::{
    FapiaoService, FapiaoServiceError, InvoiceSource, IssueIntent, ReceiveIntent,
};
