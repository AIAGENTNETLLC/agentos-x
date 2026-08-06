//! office-finance dispatch（L0 主链 C 闭环）。

use rust_decimal::Decimal;
use serde::Deserialize;
use std::str::FromStr;
use std::sync::Arc;

use office_suite_core::{InstanceContext, OfficeDispatchError, OfficePgBackend};

use crate::{
    capability::capability_ids,
    connector::{FinanceConnectorConfig, FinanceTransport, PlaceholderFinanceTransport},
    report::{reconcile as do_reconcile, ReportEngine},
    store::FinanceStore,
    tax_form::{export_tax_form, TaxFormExportRequest},
    voucher::{Account, AccountType, Direction, Voucher, VoucherEntry},
};

#[derive(Debug, Deserialize)]
struct LedgerRecordArgs {
    organization_id: Option<String>,
    voucher_no: Option<String>,
    booking_date: String,
    entries: Vec<VoucherEntryArg>,
    #[serde(default)]
    remark: Option<String>,
    #[serde(default)]
    push_external: bool,
}

#[derive(Debug, Deserialize)]
struct VoucherEntryArg {
    account_code: String,
    direction: String,
    amount: String,
    #[serde(default)]
    summary: String,
    /// asset/liability/equity/revenue/expense — 税表汇总用
    #[serde(default)]
    account_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ReconcileArgs {
    book_amount: String,
    external_amount: String,
}

#[derive(Debug, Deserialize)]
struct ReportArgs {
    accounts: Vec<AccountArg>,
    #[serde(default)]
    vouchers: Vec<VoucherInputArg>,
    /// true = 从 DB 读已过账凭证
    #[serde(default)]
    from_db: bool,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct AccountArg {
    code: String,
    name: String,
    account_type: String,
}

#[derive(Debug, Deserialize)]
struct VoucherInputArg {
    organization_id: Option<String>,
    voucher_no: Option<String>,
    booking_date: String,
    entries: Vec<VoucherEntryArg>,
    #[serde(default)]
    remark: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TaxFormArgs {
    jurisdiction: String,
    tax_year: i32,
    taxpayer_name: String,
    #[serde(default)]
    taxpayer_id: Option<String>,
    /// 手工覆盖；缺省从 DB period_summary 读
    #[serde(default)]
    gross_income: Option<String>,
    #[serde(default)]
    expenses: Option<String>,
    #[serde(default)]
    currency: Option<String>,
    /// 默认 true：优先读库
    #[serde(default = "default_true")]
    from_ledger: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct PeriodSummaryArgs {
    #[serde(default)]
    year: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct VoidArgs {
    voucher_id: String,
}

#[derive(Debug, Deserialize)]
struct ListArgs {
    #[serde(default)]
    limit: Option<i64>,
}

/// office-finance 统一 dispatch。
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    match cap_id {
        capability_ids::LEDGER_RECORD => ledger_record(args, ctx, backend).await,
        capability_ids::RECONCILE => reconcile_cap(args).await,
        capability_ids::REPORT => report_cap(args, ctx, backend).await,
        capability_ids::TAX_FORM_EXPORT => tax_form_export(args, ctx, backend).await,
        capability_ids::PERIOD_SUMMARY => period_summary_cap(args, ctx, backend).await,
        capability_ids::LEDGER_VOID => ledger_void(args, ctx, backend).await,
        capability_ids::LEDGER_LIST => ledger_list(args, ctx, backend).await,
        _ => Err(OfficeDispatchError::UnknownCapability(cap_id.to_string())),
    }
}

fn parse_decimal(s: &str, field: &str) -> Result<Decimal, OfficeDispatchError> {
    Decimal::from_str(s.trim()).map_err(|e| {
        OfficeDispatchError::Validation(format!("{field} 金额格式无效（需十进制数字）：{e}"))
    })
}

fn parse_date(s: &str) -> Result<chrono::NaiveDate, OfficeDispatchError> {
    chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").map_err(|e| {
        OfficeDispatchError::Validation(format!("booking_date 格式无效（需 YYYY-MM-DD）：{e}"))
    })
}

fn parse_direction(s: &str) -> Result<Direction, OfficeDispatchError> {
    match s.trim() {
        "debit" => Ok(Direction::Debit),
        "credit" => Ok(Direction::Credit),
        other => Err(OfficeDispatchError::Validation(format!(
            "direction 无效（需 debit / credit）：{other}"
        ))),
    }
}

fn parse_account_type(s: &str) -> Result<AccountType, OfficeDispatchError> {
    match s.trim() {
        "asset" => Ok(AccountType::Asset),
        "liability" => Ok(AccountType::Liability),
        "equity" => Ok(AccountType::Equity),
        "revenue" => Ok(AccountType::Revenue),
        "expense" => Ok(AccountType::Expense),
        other => Err(OfficeDispatchError::Validation(format!(
            "account_type 无效（需 asset/liability/equity/revenue/expense）：{other}"
        ))),
    }
}

fn build_entries(
    raw: Vec<VoucherEntryArg>,
) -> Result<(Vec<VoucherEntry>, Vec<Option<AccountType>>), OfficeDispatchError> {
    let mut entries = Vec::new();
    let mut types = Vec::new();
    for e in raw {
        entries.push(VoucherEntry {
            account_code: e.account_code,
            direction: parse_direction(&e.direction)?,
            amount: parse_decimal(&e.amount, "entry.amount")?,
            summary: e.summary,
        });
        types.push(match e.account_type {
            Some(ref t) if !t.is_empty() => Some(parse_account_type(t)?),
            _ => None,
        });
    }
    Ok((entries, types))
}

fn build_transport() -> Arc<dyn FinanceTransport> {
    let cfg = FinanceConnectorConfig::from_env();
    if cfg.is_external_configured() {
        Arc::new(PlaceholderFinanceTransport::external_configured())
    } else {
        Arc::new(PlaceholderFinanceTransport::local_only())
    }
}

async fn ledger_record(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: LedgerRecordArgs = serde_json::from_value(args)?;
    let org_id = a
        .organization_id
        .unwrap_or_else(|| ctx.organization_id().to_string());
    let booking_date = parse_date(&a.booking_date)?;
    let (entries, account_types) = build_entries(a.entries)?;

    let voucher = Voucher::create(org_id, a.voucher_no, booking_date, entries, a.remark)
        .map_err(|e| OfficeDispatchError::Validation(format!("凭证校验失败：{e}")))?;

    let store = FinanceStore::new(backend.pool().clone(), ctx);
    store
        .ensure_schema()
        .await
        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
    let saved = store
        .insert_voucher(&voucher, &account_types)
        .await
        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;

    let push_result = if a.push_external {
        let transport = build_transport();
        match transport.push_voucher(&saved).await {
            Ok(ref_id) => Some(serde_json::json!({ "external_ref": ref_id })),
            Err(e) => Some(serde_json::json!({
                "external_push_error": e.to_string(),
                "note": "外部云财务未配或待商务签约·本地已持久化"
            })),
        }
    } else {
        None
    };

    Ok(serde_json::json!({
        "status": "recorded",
        "persisted": true,
        "voucher_id": saved.voucher_id,
        "voucher_no": saved.voucher_no,
        "booking_date": saved.booking_date.to_string(),
        "debit_total": saved.debit_total().to_string(),
        "credit_total": saved.credit_total().to_string(),
        "entry_count": saved.entries.len(),
        "external_push": push_result,
    }))
}

async fn reconcile_cap(args: serde_json::Value) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: ReconcileArgs = serde_json::from_value(args)?;
    let book = parse_decimal(&a.book_amount, "book_amount")?;
    let external = parse_decimal(&a.external_amount, "external_amount")?;
    let result = do_reconcile(book, external);
    Ok(serde_json::json!({
        "book_amount": result.book_amount,
        "external_amount": result.external_amount,
        "difference": result.difference,
        "matched": result.matched,
    }))
}

async fn report_cap(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: ReportArgs = serde_json::from_value(args)?;
    let accounts: Vec<Account> = a
        .accounts
        .into_iter()
        .map(|x| {
            Ok(Account {
                code: x.code,
                name: x.name,
                account_type: parse_account_type(&x.account_type)?,
            })
        })
        .collect::<Result<_, OfficeDispatchError>>()?;

    let vouchers = if a.from_db {
        let store = FinanceStore::new(backend.pool().clone(), ctx);
        store
            .ensure_schema()
            .await
            .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
        store
            .list_vouchers(a.limit.unwrap_or(500))
            .await
            .map_err(|e| OfficeDispatchError::Store(e.to_string()))?
    } else {
        let mut list = Vec::new();
        for v in a.vouchers {
            let org = v
                .organization_id
                .unwrap_or_else(|| ctx.organization_id().to_string());
            let (entries, _) = build_entries(v.entries)?;
            list.push(
                Voucher::create(org, v.voucher_no, parse_date(&v.booking_date)?, entries, v.remark)
                    .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?,
            );
        }
        list
    };

    let engine = ReportEngine::new(accounts);
    let bs = engine.balance_sheet(&vouchers);
    let is = engine.income_statement(&vouchers);
    Ok(serde_json::json!({
        "balance_sheet": bs,
        "income_statement": is,
        "voucher_count": vouchers.len(),
        "from_db": a.from_db,
    }))
}

async fn period_summary_cap(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: PeriodSummaryArgs = serde_json::from_value(args).unwrap_or(PeriodSummaryArgs { year: None });
    let store = FinanceStore::new(backend.pool().clone(), ctx);
    store
        .ensure_schema()
        .await
        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
    let s = store
        .period_summary(a.year)
        .await
        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
    Ok(serde_json::to_value(s)?)
}

async fn tax_form_export(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: TaxFormArgs = serde_json::from_value(args)?;
    let (gross, expenses) = if a.from_ledger && a.gross_income.is_none() {
        let store = FinanceStore::new(backend.pool().clone(), ctx);
        store
            .ensure_schema()
            .await
            .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
        let s = store
            .period_summary(Some(a.tax_year))
            .await
            .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
        (s.gross_income, s.expenses)
    } else {
        (
            a.gross_income.unwrap_or_else(|| "0".into()),
            a.expenses.unwrap_or_else(|| "0".into()),
        )
    };

    let currency = a.currency.unwrap_or_else(|| {
        if a.jurisdiction.eq_ignore_ascii_case("DE") {
            "EUR".into()
        } else {
            "USD".into()
        }
    });

    let req = TaxFormExportRequest {
        jurisdiction: a.jurisdiction,
        tax_year: a.tax_year,
        taxpayer_name: a.taxpayer_name,
        taxpayer_id: a.taxpayer_id,
        gross_income: gross,
        expenses,
        currency,
    };
    let result = export_tax_form(&req).map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
    Ok(serde_json::json!({
        "status": "ok",
        "result": result,
    }))
}

async fn ledger_void(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: VoidArgs = serde_json::from_value(args)?;
    let store = FinanceStore::new(backend.pool().clone(), ctx);
    store
        .ensure_schema()
        .await
        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
    store
        .void_voucher(&a.voucher_id)
        .await
        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
    Ok(serde_json::json!({ "status": "void", "voucher_id": a.voucher_id }))
}

async fn ledger_list(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: ListArgs = serde_json::from_value(args).unwrap_or(ListArgs { limit: None });
    let store = FinanceStore::new(backend.pool().clone(), ctx);
    store
        .ensure_schema()
        .await
        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
    let list = store
        .list_vouchers(a.limit.unwrap_or(50))
        .await
        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
    Ok(serde_json::json!({ "count": list.len(), "vouchers": list }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_direction_ok() {
        assert!(matches!(parse_direction("debit").unwrap(), Direction::Debit));
    }

    #[test]
    fn tax_form_manual_us() {
        let req = TaxFormExportRequest {
            jurisdiction: "US".into(),
            tax_year: 2025,
            taxpayer_name: "T".into(),
            taxpayer_id: None,
            gross_income: "10".into(),
            expenses: "3".into(),
            currency: "USD".into(),
        };
        let r = export_tax_form(&req).unwrap();
        assert!(r.printable_text.contains("SCHEDULE C"));
    }

    #[tokio::test]
    async fn unknown_cap() {
        let ctx = InstanceContext::new("o", "i").unwrap();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect_lazy("postgres://u:p@127.0.0.1:1/db")
            .unwrap();
        let backend = OfficePgBackend::from_pool(pool);
        let err = dispatch("office.finance.nope", json!({}), &ctx, &backend)
            .await
            .unwrap_err();
        assert!(matches!(err, OfficeDispatchError::UnknownCapability(_)));
    }
}
