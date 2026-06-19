//! 报表汇总骨架（资产负债表 / 利润表）+ 对账。
//!
//! 从一批凭证（[`crate::voucher::Voucher`]）+ 科目表汇总科目余额，
//! 出**资产负债表**（资产 = 负债 + 权益）与**利润表**（收入 - 费用 = 利润）。
//! 本批次是纯内存汇总骨架（不落库·不接真财务 API）；真链路经 L1 适配国内云财务（待签约）。

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::voucher::{Account, AccountType, Direction, Voucher};

/// 单科目余额（按科目类别的“增加”方向取净额·正数 = 该科目正常余额）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountBalance {
    pub code: String,
    pub name: String,
    pub account_type: AccountType,
    /// 借方累计。
    pub debit_total: Decimal,
    /// 贷方累计。
    pub credit_total: Decimal,
    /// 净余额（按科目正常方向：资产/费用 = 借-贷；负债/权益/收入 = 贷-借）。
    pub balance: Decimal,
}

/// 资产负债表。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BalanceSheet {
    pub total_assets: Decimal,
    pub total_liabilities: Decimal,
    pub total_equity: Decimal,
    /// 本期利润（收入 - 费用·并入权益使恒等成立）。
    pub net_profit: Decimal,
}

impl BalanceSheet {
    /// 会计恒等式是否成立：资产 = 负债 + 权益 + 本期利润。
    pub fn is_balanced(&self) -> bool {
        self.total_assets == self.total_liabilities + self.total_equity + self.net_profit
    }
}

/// 利润表。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomeStatement {
    pub total_revenue: Decimal,
    pub total_expense: Decimal,
    /// 净利润 = 收入 - 费用。
    pub net_profit: Decimal,
}

/// 报表引擎（科目表 + 凭证 → 余额 / 报表·纯内存汇总）。
pub struct ReportEngine {
    accounts: BTreeMap<String, Account>,
}

impl ReportEngine {
    /// 用科目表构造。
    pub fn new(accounts: Vec<Account>) -> Self {
        Self {
            accounts: accounts.into_iter().map(|a| (a.code.clone(), a)).collect(),
        }
    }

    /// 汇总所有科目余额（遍历凭证分录累计借贷）。
    pub fn account_balances(&self, vouchers: &[Voucher]) -> Vec<AccountBalance> {
        // code -> (debit, credit)
        let mut acc: BTreeMap<String, (Decimal, Decimal)> = BTreeMap::new();
        for v in vouchers {
            for e in &v.entries {
                let slot = acc.entry(e.account_code.clone()).or_default();
                match e.direction {
                    Direction::Debit => slot.0 += e.amount,
                    Direction::Credit => slot.1 += e.amount,
                }
            }
        }
        acc.into_iter()
            .filter_map(|(code, (debit, credit))| {
                let account = self.accounts.get(&code)?;
                let balance = match account.account_type.increase_direction() {
                    Direction::Debit => debit - credit,
                    Direction::Credit => credit - debit,
                };
                Some(AccountBalance {
                    code: account.code.clone(),
                    name: account.name.clone(),
                    account_type: account.account_type,
                    debit_total: debit,
                    credit_total: credit,
                    balance,
                })
            })
            .collect()
    }

    /// 出利润表。
    pub fn income_statement(&self, vouchers: &[Voucher]) -> IncomeStatement {
        let balances = self.account_balances(vouchers);
        let mut revenue = Decimal::ZERO;
        let mut expense = Decimal::ZERO;
        for b in &balances {
            match b.account_type {
                AccountType::Revenue => revenue += b.balance,
                AccountType::Expense => expense += b.balance,
                _ => {}
            }
        }
        IncomeStatement {
            total_revenue: revenue,
            total_expense: expense,
            net_profit: revenue - expense,
        }
    }

    /// 出资产负债表（本期利润并入·校验恒等式）。
    pub fn balance_sheet(&self, vouchers: &[Voucher]) -> BalanceSheet {
        let balances = self.account_balances(vouchers);
        let mut assets = Decimal::ZERO;
        let mut liabilities = Decimal::ZERO;
        let mut equity = Decimal::ZERO;
        for b in &balances {
            match b.account_type {
                AccountType::Asset => assets += b.balance,
                AccountType::Liability => liabilities += b.balance,
                AccountType::Equity => equity += b.balance,
                _ => {}
            }
        }
        let is = self.income_statement(vouchers);
        BalanceSheet {
            total_assets: assets,
            total_liabilities: liabilities,
            total_equity: equity,
            net_profit: is.net_profit,
        }
    }
}

/// 对账结果（账面 vs 外部·如银行流水）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconciliationResult {
    /// 账面金额。
    pub book_amount: Decimal,
    /// 外部金额（银行流水 / 对账单）。
    pub external_amount: Decimal,
    /// 差额（账面 - 外部）。
    pub difference: Decimal,
    /// 是否平账（差额为 0）。
    pub matched: bool,
}

/// 简单对账：账面金额 vs 外部金额。
pub fn reconcile(book_amount: Decimal, external_amount: Decimal) -> ReconciliationResult {
    let difference = book_amount - external_amount;
    ReconciliationResult {
        book_amount,
        external_amount,
        difference,
        matched: difference == Decimal::ZERO,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voucher::VoucherEntry;
    use chrono::NaiveDate;

    fn d(v: i64) -> Decimal {
        Decimal::new(v, 0)
    }

    fn accounts() -> Vec<Account> {
        vec![
            Account { code: "1002".into(), name: "银行存款".into(), account_type: AccountType::Asset },
            Account { code: "6001".into(), name: "主营业务收入".into(), account_type: AccountType::Revenue },
            Account { code: "2221".into(), name: "应交税费".into(), account_type: AccountType::Liability },
            Account { code: "6601".into(), name: "管理费用".into(), account_type: AccountType::Expense },
            Account { code: "1001".into(), name: "库存现金".into(), account_type: AccountType::Asset },
        ]
    }

    fn entry(code: &str, dir: Direction, amount: i64) -> VoucherEntry {
        VoucherEntry { account_code: code.into(), direction: dir, amount: d(amount), summary: "t".into() }
    }

    fn sample_vouchers() -> Vec<Voucher> {
        // 收入：借 银行 1130 / 贷 收入 1000 + 应交税费 130
        let v1 = Voucher::create(
            "org",
            None,
            NaiveDate::from_ymd_opt(2026, 6, 1).unwrap(),
            vec![
                entry("1002", Direction::Debit, 1130),
                entry("6001", Direction::Credit, 1000),
                entry("2221", Direction::Credit, 130),
            ],
            None,
        )
        .unwrap();
        // 费用：借 管理费用 200 / 贷 库存现金 200
        let v2 = Voucher::create(
            "org",
            None,
            NaiveDate::from_ymd_opt(2026, 6, 2).unwrap(),
            vec![
                entry("6601", Direction::Debit, 200),
                entry("1001", Direction::Credit, 200),
            ],
            None,
        )
        .unwrap();
        vec![v1, v2]
    }

    #[test]
    fn income_statement_sums_revenue_minus_expense() {
        let eng = ReportEngine::new(accounts());
        let is = eng.income_statement(&sample_vouchers());
        assert_eq!(is.total_revenue, d(1000));
        assert_eq!(is.total_expense, d(200));
        assert_eq!(is.net_profit, d(800));
    }

    #[test]
    fn balance_sheet_identity_holds() {
        let eng = ReportEngine::new(accounts());
        let bs = eng.balance_sheet(&sample_vouchers());
        // 资产：银行 1130 + 现金 -200 = 930；负债：应交税费 130；权益 0；本期利润 800
        assert_eq!(bs.total_assets, d(930));
        assert_eq!(bs.total_liabilities, d(130));
        assert_eq!(bs.total_equity, d(0));
        assert_eq!(bs.net_profit, d(800));
        // 资产 930 = 负债 130 + 权益 0 + 利润 800
        assert!(bs.is_balanced());
    }

    #[test]
    fn account_balances_respect_normal_direction() {
        let eng = ReportEngine::new(accounts());
        let balances = eng.account_balances(&sample_vouchers());
        let bank = balances.iter().find(|b| b.code == "1002").unwrap();
        assert_eq!(bank.balance, d(1130));
        let revenue = balances.iter().find(|b| b.code == "6001").unwrap();
        assert_eq!(revenue.balance, d(1000));
    }

    #[test]
    fn reconcile_matched_and_mismatched() {
        let r = reconcile(d(1000), d(1000));
        assert!(r.matched);
        assert_eq!(r.difference, d(0));
        let r2 = reconcile(d(1000), d(950));
        assert!(!r2.matched);
        assert_eq!(r2.difference, d(50));
    }
}
