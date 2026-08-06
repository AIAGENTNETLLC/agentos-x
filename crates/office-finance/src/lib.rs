//! office-finance — AgentOS X 办公套件 · 财务（L0 主链 C）。
//!
//! - 本地 PG `finance` schema 凭证落库
//! - 对账 / 报表
//! - 纳税申报表可打印导出（US/DE）
//! - 云财务 connector 占位（真联调待签约）

pub mod capability;
pub mod connector;
pub mod dispatch;
pub use dispatch::dispatch;
pub mod report;
pub mod store;
pub mod tax_form;
pub mod voucher;

pub use capability::register_finance_capabilities;
pub use connector::{
    FinanceConnectorConfig, FinanceConnectorError, FinanceProvider, FinanceTransport,
    PlaceholderFinanceTransport,
};
pub use report::{
    reconcile, AccountBalance, BalanceSheet, IncomeStatement, ReconciliationResult, ReportEngine,
};
pub use store::{FinanceStore, FinanceStoreError, PeriodSummary, FINANCE_SCHEMA};
pub use tax_form::{export_tax_form, TaxFormError, TaxFormExportRequest, TaxFormExportResult};
pub use voucher::{Account, AccountType, Direction, Voucher, VoucherEntry, VoucherError};
