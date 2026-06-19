//! 记账凭证领域模型 + 借贷平衡校验（复式记账核心）。
//!
//! 中国会计准则复式记账：一张凭证（[`Voucher`]）含多条分录（[`VoucherEntry`]），
//! 每条分录指定科目 + 方向（借 / 贷）+ 金额。凭证必须**借贷平衡**（借方合计 = 贷方合计），
//! 不平衡的凭证不予过账（[`VoucherError::Unbalanced`]）。

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 记账方向（借 / 贷）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// 借方（Debit）。
    Debit,
    /// 贷方（Credit）。
    Credit,
}

impl Direction {
    /// 稳定字符串（落库值）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Debit => "debit",
            Self::Credit => "credit",
        }
    }
}

/// 会计科目类别（资产/负债/权益/成本/损益·决定报表归属与余额方向）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountType {
    /// 资产（借方增·进资产负债表）。
    Asset,
    /// 负债（贷方增·进资产负债表）。
    Liability,
    /// 所有者权益（贷方增·进资产负债表）。
    Equity,
    /// 收入（贷方增·进利润表）。
    Revenue,
    /// 费用 / 成本（借方增·进利润表）。
    Expense,
}

impl AccountType {
    /// 稳定字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Asset => "asset",
            Self::Liability => "liability",
            Self::Equity => "equity",
            Self::Revenue => "revenue",
            Self::Expense => "expense",
        }
    }

    /// 是否进资产负债表（资产/负债/权益）。
    pub fn is_balance_sheet(&self) -> bool {
        matches!(self, Self::Asset | Self::Liability | Self::Equity)
    }

    /// 是否进利润表（收入/费用）。
    pub fn is_income_statement(&self) -> bool {
        matches!(self, Self::Revenue | Self::Expense)
    }

    /// 该类科目的“增加”方向（资产/费用借增·负债/权益/收入贷增）。
    pub fn increase_direction(&self) -> Direction {
        match self {
            Self::Asset | Self::Expense => Direction::Debit,
            Self::Liability | Self::Equity | Self::Revenue => Direction::Credit,
        }
    }
}

/// 会计科目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    /// 科目编码（如 `1001` 库存现金）。
    pub code: String,
    /// 科目名称。
    pub name: String,
    /// 科目类别。
    pub account_type: AccountType,
}

/// 凭证分录（一条借 / 贷记录）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoucherEntry {
    /// 科目编码。
    pub account_code: String,
    /// 借 / 贷方向。
    pub direction: Direction,
    /// 金额（恒为正·方向由 `direction` 表达）。
    pub amount: Decimal,
    /// 摘要（中文）。
    pub summary: String,
}

/// 记账凭证（一张凭证多条分录·必须借贷平衡）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Voucher {
    /// 凭证 id（`vch-<uuid>`）。
    pub voucher_id: String,
    /// 组织号（实例级常量）。
    pub organization_id: String,
    /// 凭证字号（如 记-001）。
    pub voucher_no: Option<String>,
    /// 记账日期。
    pub booking_date: NaiveDate,
    /// 分录集合。
    pub entries: Vec<VoucherEntry>,
    /// 凭证摘要。
    pub remark: Option<String>,
    /// 创建时间。
    pub created_at: DateTime<Utc>,
}

/// 凭证 / 财务错误。
#[derive(Debug, thiserror::Error)]
pub enum VoucherError {
    /// 借贷不平衡（借方合计 ≠ 贷方合计·不予过账）。
    #[error("voucher unbalanced: debit {debit} != credit {credit}")]
    Unbalanced { debit: Decimal, credit: Decimal },
    /// 分录为空（凭证至少一条借一条贷）。
    #[error("voucher must have at least one debit and one credit entry")]
    EmptyEntries,
    /// 金额非正（金额恒为正·方向由 direction 表达）。
    #[error("entry amount must be positive: {0}")]
    NonPositiveAmount(Decimal),
    /// 科目不存在。
    #[error("account not found: {0}")]
    AccountNotFound(String),
}

impl Voucher {
    /// 构造一张凭证（校借贷平衡 + 金额为正 + 非空·不平衡直接拒）。
    pub fn create(
        organization_id: impl Into<String>,
        voucher_no: Option<String>,
        booking_date: NaiveDate,
        entries: Vec<VoucherEntry>,
        remark: Option<String>,
    ) -> Result<Self, VoucherError> {
        Self::validate_entries(&entries)?;
        Ok(Self {
            voucher_id: format!("vch-{}", Uuid::new_v4()),
            organization_id: organization_id.into(),
            voucher_no,
            booking_date,
            entries,
            remark,
            created_at: Utc::now(),
        })
    }

    /// 借方合计。
    pub fn debit_total(&self) -> Decimal {
        self.entries
            .iter()
            .filter(|e| e.direction == Direction::Debit)
            .map(|e| e.amount)
            .sum()
    }

    /// 贷方合计。
    pub fn credit_total(&self) -> Decimal {
        self.entries
            .iter()
            .filter(|e| e.direction == Direction::Credit)
            .map(|e| e.amount)
            .sum()
    }

    /// 是否借贷平衡。
    pub fn is_balanced(&self) -> bool {
        self.debit_total() == self.credit_total()
    }

    /// 校验分录集合（非空 + 金额为正 + 有借有贷 + 借贷平衡）。
    pub fn validate_entries(entries: &[VoucherEntry]) -> Result<(), VoucherError> {
        if entries.is_empty() {
            return Err(VoucherError::EmptyEntries);
        }
        let mut has_debit = false;
        let mut has_credit = false;
        let mut debit = Decimal::ZERO;
        let mut credit = Decimal::ZERO;
        for e in entries {
            if e.amount <= Decimal::ZERO {
                return Err(VoucherError::NonPositiveAmount(e.amount));
            }
            match e.direction {
                Direction::Debit => {
                    has_debit = true;
                    debit += e.amount;
                }
                Direction::Credit => {
                    has_credit = true;
                    credit += e.amount;
                }
            }
        }
        if !has_debit || !has_credit {
            return Err(VoucherError::EmptyEntries);
        }
        if debit != credit {
            return Err(VoucherError::Unbalanced { debit, credit });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(v: i64) -> Decimal {
        Decimal::new(v, 0)
    }

    fn entry(code: &str, dir: Direction, amount: i64) -> VoucherEntry {
        VoucherEntry {
            account_code: code.into(),
            direction: dir,
            amount: d(amount),
            summary: "测试".into(),
        }
    }

    #[test]
    fn balanced_voucher_passes() {
        // 借：银行存款 1130；贷：主营业务收入 1000 + 应交税费 130
        let entries = vec![
            entry("1002", Direction::Debit, 1130),
            entry("6001", Direction::Credit, 1000),
            entry("2221", Direction::Credit, 130),
        ];
        let v = Voucher::create(
            "org-test",
            Some("记-001".into()),
            NaiveDate::from_ymd_opt(2026, 6, 15).unwrap(),
            entries,
            None,
        )
        .unwrap();
        assert!(v.is_balanced());
        assert_eq!(v.debit_total(), d(1130));
        assert_eq!(v.credit_total(), d(1130));
        assert!(v.voucher_id.starts_with("vch-"));
    }

    #[test]
    fn unbalanced_voucher_rejected() {
        let entries = vec![
            entry("1002", Direction::Debit, 1130),
            entry("6001", Direction::Credit, 1000),
        ];
        let err = Voucher::create(
            "org-test",
            None,
            NaiveDate::from_ymd_opt(2026, 6, 15).unwrap(),
            entries,
            None,
        )
        .unwrap_err();
        match err {
            VoucherError::Unbalanced { debit, credit } => {
                assert_eq!(debit, d(1130));
                assert_eq!(credit, d(1000));
            }
            _ => panic!("expected Unbalanced"),
        }
    }

    #[test]
    fn voucher_needs_both_debit_and_credit() {
        let only_debit = vec![
            entry("1002", Direction::Debit, 500),
            entry("1001", Direction::Debit, 500),
        ];
        assert!(matches!(
            Voucher::validate_entries(&only_debit),
            Err(VoucherError::EmptyEntries)
        ));
    }

    #[test]
    fn non_positive_amount_rejected() {
        let entries = vec![
            VoucherEntry {
                account_code: "1002".into(),
                direction: Direction::Debit,
                amount: Decimal::ZERO,
                summary: "零".into(),
            },
            entry("6001", Direction::Credit, 100),
        ];
        assert!(matches!(
            Voucher::validate_entries(&entries),
            Err(VoucherError::NonPositiveAmount(_))
        ));
    }

    #[test]
    fn empty_rejected() {
        assert!(matches!(
            Voucher::validate_entries(&[]),
            Err(VoucherError::EmptyEntries)
        ));
    }

    #[test]
    fn account_type_directions_and_reports() {
        assert_eq!(AccountType::Asset.increase_direction(), Direction::Debit);
        assert_eq!(AccountType::Revenue.increase_direction(), Direction::Credit);
        assert!(AccountType::Liability.is_balance_sheet());
        assert!(AccountType::Expense.is_income_statement());
        assert!(!AccountType::Revenue.is_balance_sheet());
    }
}
