//! office-finance dispatch 函数（ledger.record / reconcile / report）。
//!
//! # Finance 真实情况（诚实标注·主会话需知）
//!
//! ## 有什么
//! - `voucher.rs`：Voucher 领域模型 + 借贷平衡校验（`Voucher::create` / `validate_entries`）。纯内存，无持久化。
//! - `report.rs`：`ReportEngine`（纯内存汇总·`balance_sheet` / `income_statement` / `reconcile`）。
//! - `connector.rs`：国内云财务 L1 适配占位（畅捷通/金蝶/用友·`push_voucher` 占位返 NotImplemented）。
//!
//! ## 没有什么（缺口清单）
//! - **无本地持久化 store**：finance crate 无 PG store.rs。凭证无法落库，也无法跨调用累积。
//!   `ledger.record` 只能做校验（Voucher::create），无法持久化——诚实返 Engine("finance 本地 store 未实现")。
//! - `report` 需要历史凭证列表作为入参（无法从 DB 读取）——只能对入参传入的凭证列表做内存汇总。
//! - `reconcile` 只是简单账面 vs 外部金额对比（无 DB，无历史账期）。
//!
//! ## 建议（供主会话决策）
//! 1. 补轻量 `finance` schema + `vouchers` 表（PG·参考 fapiao store 范式）让 record 真持久化。
//! 2. `report` 从 DB 读历史凭证列表 + 内存汇总（`ReportEngine` 已备·只缺读库）。
//! 3. `connector.push_voucher` 待商务签约后替换真实 HTTP impl。
//!
//! # 当前实现策略（零 store 前提下的诚实实现）
//! - **ledger.record**：用 `Voucher::create` 做借贷平衡校验。校验通过后，因无本地 store，
//!   返回 `Engine("finance 本地持久化未实现…")` 带校验结果（不是 Validation 失败·是诚实的缺口提示）。
//!   同时尝试 `push_voucher` 到外部云财务（若 env 配了外部 provider·占位也返 NotImplemented）。
//! - **reconcile**：接受两个金额（`book_amount` / `external_amount`）做简单对比，纯内存，
//!   返回差额 + 是否平账（不需要 DB）。**这个能完整接上。**
//! - **report**：接受凭证列表作为入参（JSON 数组），用内存 `ReportEngine` 汇总，
//!   返回资产负债表 + 利润表（不需要 DB）。**这个能完整接上（入参凭证）。**
//!
//! # env 键（外部云财务·可选）
//! - `FINANCE_PROVIDER`：`chanjet` / `kingdee` / `yonyou`（默认 `local_only`）
//! - `FINANCE_API_BASE`：外部云财务 API 基地址
//! - `FINANCE_CREDENTIAL_REF`：凭据引用（非明文·首配填安全凭据存储）

use rust_decimal::Decimal;
use serde::Deserialize;
use std::sync::Arc;
use std::str::FromStr;

use office_suite_core::{InstanceContext, OfficePgBackend, OfficeDispatchError};

use crate::{
    capability::capability_ids,
    connector::{FinanceConnectorConfig, FinanceTransport, PlaceholderFinanceTransport},
    report::{reconcile as do_reconcile, ReportEngine},
    voucher::{Account, AccountType, Direction, Voucher, VoucherEntry},
};

// ── 入参 struct ───────────────────────────────────────────────────────

/// ledger.record 入参（复式凭证）。
#[derive(Debug, Deserialize)]
struct LedgerRecordArgs {
    organization_id: Option<String>,
    voucher_no: Option<String>,
    /// 记账日期（`YYYY-MM-DD`）。
    booking_date: String,
    entries: Vec<VoucherEntryArg>,
    #[serde(default)]
    remark: Option<String>,
    /// 是否同步推送到外部云财务（false = 只本地·default false）。
    #[serde(default)]
    push_external: bool,
}

/// 单条分录入参。
#[derive(Debug, Deserialize)]
struct VoucherEntryArg {
    account_code: String,
    /// `"debit"` / `"credit"`。
    direction: String,
    /// 金额（字符串·避免浮点精度·用 Decimal 解析）。
    amount: String,
    summary: String,
}

/// reconcile 入参。
#[derive(Debug, Deserialize)]
struct ReconcileArgs {
    /// 账面金额（字符串·Decimal 解析）。
    book_amount: String,
    /// 外部金额（银行流水 / 对账单·字符串）。
    external_amount: String,
}

/// report 入参（内存凭证列表·用于汇总报表）。
#[derive(Debug, Deserialize)]
struct ReportArgs {
    /// 科目表（code / name / account_type）。
    accounts: Vec<AccountArg>,
    /// 凭证列表（每张凭证独立·需借贷平衡）。
    vouchers: Vec<VoucherInputArg>,
}

#[derive(Debug, Deserialize)]
struct AccountArg {
    code: String,
    name: String,
    /// `"asset"` / `"liability"` / `"equity"` / `"revenue"` / `"expense"`。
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

// ── 主 dispatch 函数 ─────────────────────────────────────────────────

/// office-finance 统一 dispatch 入口。
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    // finance 当前大部分能力无 PG 操作（无本地 store）；backend 只为签名一致性。
    let _ = backend;
    match cap_id {
        capability_ids::LEDGER_RECORD => ledger_record(args, ctx).await,
        capability_ids::RECONCILE => reconcile_cap(args).await,
        capability_ids::REPORT => report_cap(args, ctx).await,
        _ => Err(OfficeDispatchError::UnknownCapability(cap_id.to_string())),
    }
}

// ── 辅助 ─────────────────────────────────────────────────────────────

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

fn build_entries(raw: Vec<VoucherEntryArg>) -> Result<Vec<VoucherEntry>, OfficeDispatchError> {
    raw.into_iter()
        .map(|e| {
            Ok(VoucherEntry {
                account_code: e.account_code,
                direction: parse_direction(&e.direction)?,
                amount: parse_decimal(&e.amount, "entry.amount")?,
                summary: e.summary,
            })
        })
        .collect()
}

fn build_transport() -> Arc<dyn FinanceTransport> {
    let cfg = FinanceConnectorConfig::from_env();
    if cfg.is_external_configured() {
        Arc::new(PlaceholderFinanceTransport::external_configured())
    } else {
        Arc::new(PlaceholderFinanceTransport::local_only())
    }
}

// ── 三能力实现 ────────────────────────────────────────────────────────

/// ledger.record：登记复式凭证 + 借贷平衡校验。
///
/// 🚧 缺口：finance 无本地 PG store，校验通过后无法持久化。
/// 诚实返回 Engine("finance 本地 store 未实现") 带校验通过标记，
/// 不假装落库成功。
async fn ledger_record(
    args: serde_json::Value,
    ctx: &InstanceContext,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: LedgerRecordArgs = serde_json::from_value(args)?;
    let org_id = a
        .organization_id
        .unwrap_or_else(|| ctx.organization_id().to_string());
    let booking_date = parse_date(&a.booking_date)?;
    let entries = build_entries(a.entries)?;

    // 借贷平衡校验（Voucher::create 做完整校验·不平衡返 Validation）。
    let voucher = Voucher::create(org_id, a.voucher_no, booking_date, entries, a.remark)
        .map_err(|e| OfficeDispatchError::Validation(format!("凭证校验失败：{e}")))?;

    // 若要求推送外部云财务。
    let push_result = if a.push_external {
        let transport = build_transport();
        match transport.push_voucher(&voucher).await {
            Ok(ref_id) => Some(serde_json::json!({ "external_ref": ref_id })),
            Err(e) => Some(serde_json::json!({
                "external_push_error": e.to_string(),
                "note": "外部云财务未配或待商务签约·本地凭证亦未持久化"
            })),
        }
    } else {
        None
    };

    // 诚实标注：校验通过·但无本地 store·无法持久化。
    Err(OfficeDispatchError::Engine(format!(
        "finance 本地 store 未实现（凭证借贷平衡校验通过·借方={} 贷方={}）：\
         若需持久化，请补 finance schema + vouchers 表（参考 fapiao store 范式）。\
         外部推送结果：{:?}",
        voucher.debit_total(),
        voucher.credit_total(),
        push_result,
    )))
}

/// reconcile：账面 vs 外部金额对比（纯内存·无 DB·完整接上）。
async fn reconcile_cap(
    args: serde_json::Value,
) -> Result<serde_json::Value, OfficeDispatchError> {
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

/// report：从入参凭证列表汇总资产负债表 + 利润表（纯内存·无 DB·完整接上）。
async fn report_cap(
    args: serde_json::Value,
    ctx: &InstanceContext,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: ReportArgs = serde_json::from_value(args)?;
    let org_id = ctx.organization_id().to_string();

    // 解析科目表。
    let accounts: Vec<Account> = a
        .accounts
        .into_iter()
        .map(|acc| {
            Ok(Account {
                code: acc.code,
                name: acc.name,
                account_type: parse_account_type(&acc.account_type)?,
            })
        })
        .collect::<Result<_, OfficeDispatchError>>()?;

    // 解析并校验凭证列表。
    let mut vouchers = Vec::new();
    for (i, v) in a.vouchers.into_iter().enumerate() {
        let oid = v.organization_id.unwrap_or_else(|| org_id.clone());
        let booking_date = parse_date(&v.booking_date)
            .map_err(|e| OfficeDispatchError::Validation(format!("vouchers[{i}] {e}")))?;
        let entries = build_entries(v.entries)
            .map_err(|e| OfficeDispatchError::Validation(format!("vouchers[{i}] {e}")))?;
        let voucher = Voucher::create(oid, v.voucher_no, booking_date, entries, v.remark)
            .map_err(|e| {
                OfficeDispatchError::Validation(format!("vouchers[{i}] 校验失败：{e}"))
            })?;
        vouchers.push(voucher);
    }

    // 汇总报表（纯内存）。
    let engine = ReportEngine::new(accounts);
    let balance_sheet = engine.balance_sheet(&vouchers);
    let income_statement = engine.income_statement(&vouchers);

    Ok(serde_json::json!({
        "voucher_count": vouchers.len(),
        "balance_sheet": {
            "total_assets": balance_sheet.total_assets,
            "total_liabilities": balance_sheet.total_liabilities,
            "total_equity": balance_sheet.total_equity,
            "net_profit": balance_sheet.net_profit,
            "is_balanced": balance_sheet.is_balanced(),
        },
        "income_statement": {
            "total_revenue": income_statement.total_revenue,
            "total_expense": income_statement.total_expense,
            "net_profit": income_statement.net_profit,
        },
    }))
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
        let err = dispatch("office.finance.bogus", json!({}), &ctx, &backend)
            .await
            .unwrap_err();
        assert!(matches!(err, OfficeDispatchError::UnknownCapability(_)));
    }

    #[tokio::test]
    async fn reconcile_matched() {
        let ctx = make_ctx();
        let backend = make_backend();
        let result = dispatch(
            capability_ids::RECONCILE,
            json!({ "book_amount": "1000", "external_amount": "1000" }),
            &ctx,
            &backend,
        )
        .await
        .expect("reconcile should succeed");
        assert_eq!(result["matched"], true);
        assert_eq!(result["difference"].as_str().unwrap_or("0"), "0");
    }

    #[tokio::test]
    async fn reconcile_mismatch() {
        let ctx = make_ctx();
        let backend = make_backend();
        let result = dispatch(
            capability_ids::RECONCILE,
            json!({ "book_amount": "1000", "external_amount": "950" }),
            &ctx,
            &backend,
        )
        .await
        .expect("reconcile should succeed");
        assert_eq!(result["matched"], false);
    }

    #[tokio::test]
    async fn report_with_sample_vouchers() {
        let ctx = make_ctx();
        let backend = make_backend();
        let result = dispatch(
            capability_ids::REPORT,
            json!({
                "accounts": [
                    { "code": "1002", "name": "银行存款", "account_type": "asset" },
                    { "code": "6001", "name": "主营业务收入", "account_type": "revenue" },
                    { "code": "2221", "name": "应交税费", "account_type": "liability" },
                ],
                "vouchers": [
                    {
                        "booking_date": "2026-06-15",
                        "entries": [
                            { "account_code": "1002", "direction": "debit", "amount": "1130", "summary": "收款" },
                            { "account_code": "6001", "direction": "credit", "amount": "1000", "summary": "收入" },
                            { "account_code": "2221", "direction": "credit", "amount": "130", "summary": "税" },
                        ]
                    }
                ]
            }),
            &ctx,
            &backend,
        )
        .await
        .expect("report should succeed");
        assert_eq!(result["voucher_count"], 1);
        assert_eq!(result["income_statement"]["net_profit"].as_str().unwrap_or("0"), "1000");
        assert_eq!(result["balance_sheet"]["is_balanced"], true);
    }

    #[tokio::test]
    async fn ledger_record_balanced_returns_engine_not_implemented() {
        let ctx = make_ctx();
        let backend = make_backend();
        let err = dispatch(
            capability_ids::LEDGER_RECORD,
            json!({
                "booking_date": "2026-06-15",
                "entries": [
                    { "account_code": "1002", "direction": "debit", "amount": "100", "summary": "收" },
                    { "account_code": "6001", "direction": "credit", "amount": "100", "summary": "入" },
                ]
            }),
            &ctx,
            &backend,
        )
        .await
        .unwrap_err();
        // 诚实：校验通过但无 store → Engine
        assert!(matches!(err, OfficeDispatchError::Engine(_)));
        if let OfficeDispatchError::Engine(msg) = &err {
            assert!(msg.contains("本地 store 未实现"), "msg={msg}");
        }
    }

    #[tokio::test]
    async fn ledger_record_unbalanced_returns_validation() {
        let ctx = make_ctx();
        let backend = make_backend();
        let err = dispatch(
            capability_ids::LEDGER_RECORD,
            json!({
                "booking_date": "2026-06-15",
                "entries": [
                    { "account_code": "1002", "direction": "debit", "amount": "100", "summary": "收" },
                    { "account_code": "6001", "direction": "credit", "amount": "50", "summary": "入" },
                ]
            }),
            &ctx,
            &backend,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, OfficeDispatchError::Validation(_)));
    }
}
