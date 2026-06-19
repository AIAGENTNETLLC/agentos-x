//! office-finance — AgentOS X 办公套件 · 财务（批次3 A-8）。
//!
//! agent 操作财务软件自主记账 / 对账 / 出报表（税务方案 §6）：国内会计准则开源软件稀缺 →
//! 走 L1 适配国内云财务 API（畅捷通 / 金蝶 / 用友）占位 + agent 财务技能骨架。
//! **公司自己的 agent 做公司自己的账**（自己装自己用·不涉代理记账）。
//!
//! # 模块
//! - [`voucher`]：记账凭证领域模型 + 借贷平衡校验（复式记账·不平衡不予过账）+ 会计科目。
//! - [`report`]：报表汇总骨架（资产负债表 / 利润表）+ 对账。
//! - [`connector`]：国内云财务 L1 适配占位（config + transport trait + 占位实现·真接入待签约）。
//! - [`capability`]：财务能力注册（让 agent 自知“我能记账/对账/出报表”）。
//!
//! # 边界
//! 本批次出领域模型 + 借贷平衡 + 报表汇总骨架 + L1 适配占位 + 能力注册；
//! 真财务 API 联调待商务签约。报表为纯内存汇总骨架，落库 / 期间结转在后续批次。

pub mod capability;
pub mod connector;
pub mod dispatch;
pub use dispatch::dispatch;
pub mod report;
pub mod voucher;

pub use capability::register_finance_capabilities;
pub use connector::{
    FinanceConnectorConfig, FinanceConnectorError, FinanceProvider, FinanceTransport,
    PlaceholderFinanceTransport,
};
pub use report::{
    reconcile, AccountBalance, BalanceSheet, IncomeStatement, ReconciliationResult, ReportEngine,
};
pub use voucher::{Account, AccountType, Direction, Voucher, VoucherEntry, VoucherError};
