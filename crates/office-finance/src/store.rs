//! office-finance 本地 PG 持久化（L0 主链 C · BP-C1）。
//!
//! schema `finance`：`vouchers` + `voucher_entries`。金额以 TEXT 存 Decimal 字符串，
//! 避免 sqlx Decimal feature 耦合。

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::voucher::{AccountType, Direction, Voucher, VoucherEntry};

/// finance schema 名。
pub const FINANCE_SCHEMA: &str = "finance";

#[derive(Debug, Error)]
pub enum FinanceStoreError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("validation: {0}")]
    Validation(String),
    #[error("serialization: {0}")]
    Serde(#[from] serde_json::Error),
}

#[derive(Clone)]
pub struct FinanceStore {
    pool: PgPool,
    organization_id: String,
}

/// 落库分录（可带 account_type 供税表汇总）。
#[derive(Debug, Clone)]
pub struct StoredEntry {
    pub entry_id: String,
    pub account_code: String,
    pub direction: Direction,
    pub amount: Decimal,
    pub summary: String,
    pub account_type: Option<AccountType>,
}

/// 期间汇总（税表 / BI 用）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct PeriodSummary {
    pub organization_id: String,
    pub voucher_count: i64,
    pub gross_income: String,
    pub expenses: String,
    pub net: String,
    pub total_debit: String,
    pub total_credit: String,
}

impl FinanceStore {
    pub fn new(pool: PgPool, ctx: &InstanceContext) -> Self {
        Self {
            pool,
            organization_id: ctx.organization_id().to_string(),
        }
    }

    pub fn with_organization(pool: PgPool, organization_id: impl Into<String>) -> Self {
        Self {
            pool,
            organization_id: organization_id.into(),
        }
    }

    pub async fn ensure_schema(&self) -> Result<(), FinanceStoreError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {FINANCE_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {FINANCE_SCHEMA}.vouchers (
                voucher_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                voucher_no TEXT,
                booking_date DATE NOT NULL,
                remark TEXT,
                status TEXT NOT NULL DEFAULT 'posted',
                debit_total TEXT NOT NULL,
                credit_total TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (organization_id, voucher_no)
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {FINANCE_SCHEMA}.voucher_entries (
                entry_id TEXT PRIMARY KEY,
                voucher_id TEXT NOT NULL REFERENCES {FINANCE_SCHEMA}.vouchers(voucher_id) ON DELETE CASCADE,
                organization_id TEXT NOT NULL,
                line_no INTEGER NOT NULL,
                account_code TEXT NOT NULL,
                direction TEXT NOT NULL,
                amount TEXT NOT NULL,
                summary TEXT NOT NULL DEFAULT '',
                account_type TEXT,
                created_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_finance_vouchers_org_date
             ON {FINANCE_SCHEMA}.vouchers (organization_id, booking_date)"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 持久化已校验凭证（含分录 account_type 可选列表，与 entries 等长或空）。
    pub async fn insert_voucher(
        &self,
        voucher: &Voucher,
        account_types: &[Option<AccountType>],
    ) -> Result<Voucher, FinanceStoreError> {
        let now = Utc::now();
        let mut tx = self.pool.begin().await?;
        sqlx::query(&format!(
            "INSERT INTO {FINANCE_SCHEMA}.vouchers
                (voucher_id, organization_id, voucher_no, booking_date, remark, status,
                 debit_total, credit_total, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,'posted',$6,$7,$8,$8)"
        ))
        .bind(&voucher.voucher_id)
        .bind(&self.organization_id)
        .bind(&voucher.voucher_no)
        .bind(voucher.booking_date)
        .bind(&voucher.remark)
        .bind(voucher.debit_total().to_string())
        .bind(voucher.credit_total().to_string())
        .bind(now)
        .execute(&mut *tx)
        .await?;

        for (i, e) in voucher.entries.iter().enumerate() {
            let entry_id = format!("ve-{}", Uuid::new_v4());
            let at = account_types.get(i).and_then(|x| x.as_ref()).map(|t| t.as_str());
            sqlx::query(&format!(
                "INSERT INTO {FINANCE_SCHEMA}.voucher_entries
                    (entry_id, voucher_id, organization_id, line_no, account_code, direction,
                     amount, summary, account_type, created_at)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"
            ))
            .bind(&entry_id)
            .bind(&voucher.voucher_id)
            .bind(&self.organization_id)
            .bind((i + 1) as i32)
            .bind(&e.account_code)
            .bind(e.direction.as_str())
            .bind(e.amount.to_string())
            .bind(&e.summary)
            .bind(at)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(voucher.clone())
    }

    pub async fn get_voucher(&self, voucher_id: &str) -> Result<Voucher, FinanceStoreError> {
        let row: Option<(
            String,
            String,
            Option<String>,
            NaiveDate,
            Option<String>,
            DateTime<Utc>,
        )> = sqlx::query_as(&format!(
            "SELECT voucher_id, organization_id, voucher_no, booking_date, remark, created_at
             FROM {FINANCE_SCHEMA}.vouchers
             WHERE voucher_id = $1 AND organization_id = $2"
        ))
        .bind(voucher_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        let (voucher_id, organization_id, voucher_no, booking_date, remark, created_at) =
            row.ok_or_else(|| FinanceStoreError::NotFound(voucher_id.to_string()))?;

        let entry_rows: Vec<(String, String, String, String, Option<String>)> = sqlx::query_as(
            &format!(
                "SELECT account_code, direction, amount, summary, account_type
                 FROM {FINANCE_SCHEMA}.voucher_entries
                 WHERE voucher_id = $1 AND organization_id = $2
                 ORDER BY line_no ASC"
            ),
        )
        .bind(&voucher_id)
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;

        let mut entries = Vec::new();
        for (account_code, direction, amount, summary, _at) in entry_rows {
            let direction = match direction.as_str() {
                "debit" => Direction::Debit,
                "credit" => Direction::Credit,
                other => {
                    return Err(FinanceStoreError::Validation(format!(
                        "bad direction: {other}"
                    )))
                }
            };
            let amount: Decimal = amount
                .parse()
                .map_err(|e| FinanceStoreError::Validation(format!("amount: {e}")))?;
            entries.push(VoucherEntry {
                account_code,
                direction,
                amount,
                summary,
            });
        }

        Ok(Voucher {
            voucher_id,
            organization_id,
            voucher_no,
            booking_date,
            entries,
            remark,
            created_at,
        })
    }

    pub async fn list_vouchers(&self, limit: i64) -> Result<Vec<Voucher>, FinanceStoreError> {
        let ids: Vec<(String,)> = sqlx::query_as(&format!(
            "SELECT voucher_id FROM {FINANCE_SCHEMA}.vouchers
             WHERE organization_id = $1 AND status = 'posted'
             ORDER BY booking_date DESC, created_at DESC
             LIMIT $2"
        ))
        .bind(&self.organization_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::new();
        for (id,) in ids {
            out.push(self.get_voucher(&id).await?);
        }
        Ok(out)
    }

    /// 作废凭证（status=void·保留历史）。
    pub async fn void_voucher(&self, voucher_id: &str) -> Result<(), FinanceStoreError> {
        let now = Utc::now();
        let n = sqlx::query(&format!(
            "UPDATE {FINANCE_SCHEMA}.vouchers SET status = 'void', updated_at = $1
             WHERE voucher_id = $2 AND organization_id = $3 AND status = 'posted'"
        ))
        .bind(now)
        .bind(voucher_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if n == 0 {
            return Err(FinanceStoreError::NotFound(voucher_id.to_string()));
        }
        Ok(())
    }

    /// 期间汇总：按 account_type 汇总收入/费用；无 type 时用 direction 粗汇总作 fallback 说明。
    pub async fn period_summary(
        &self,
        year: Option<i32>,
    ) -> Result<PeriodSummary, FinanceStoreError> {
        let rows: Vec<(String, String, Option<String>, NaiveDate)> = if let Some(y) = year {
            let start = NaiveDate::from_ymd_opt(y, 1, 1).unwrap();
            let end = NaiveDate::from_ymd_opt(y, 12, 31).unwrap();
            sqlx::query_as(&format!(
                "SELECT e.direction, e.amount, e.account_type, v.booking_date
                 FROM {FINANCE_SCHEMA}.voucher_entries e
                 JOIN {FINANCE_SCHEMA}.vouchers v ON v.voucher_id = e.voucher_id
                 WHERE e.organization_id = $1 AND v.status = 'posted'
                   AND v.booking_date >= $2 AND v.booking_date <= $3"
            ))
            .bind(&self.organization_id)
            .bind(start)
            .bind(end)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query_as(&format!(
                "SELECT e.direction, e.amount, e.account_type, v.booking_date
                 FROM {FINANCE_SCHEMA}.voucher_entries e
                 JOIN {FINANCE_SCHEMA}.vouchers v ON v.voucher_id = e.voucher_id
                 WHERE e.organization_id = $1 AND v.status = 'posted'"
            ))
            .bind(&self.organization_id)
            .fetch_all(&self.pool)
            .await?
        };

        let mut gross = Decimal::ZERO;
        let mut expenses = Decimal::ZERO;
        let mut total_debit = Decimal::ZERO;
        let mut total_credit = Decimal::ZERO;

        // voucher_count: count distinct via second query
        let voucher_count: (i64,) = if let Some(y) = year {
            let start = NaiveDate::from_ymd_opt(y, 1, 1).unwrap();
            let end = NaiveDate::from_ymd_opt(y, 12, 31).unwrap();
            sqlx::query_as(&format!(
                "SELECT COUNT(*)::bigint FROM {FINANCE_SCHEMA}.vouchers
                 WHERE organization_id = $1 AND status = 'posted'
                   AND booking_date >= $2 AND booking_date <= $3"
            ))
            .bind(&self.organization_id)
            .bind(start)
            .bind(end)
            .fetch_one(&self.pool)
            .await?
        } else {
            sqlx::query_as(&format!(
                "SELECT COUNT(*)::bigint FROM {FINANCE_SCHEMA}.vouchers
                 WHERE organization_id = $1 AND status = 'posted'"
            ))
            .bind(&self.organization_id)
            .fetch_one(&self.pool)
            .await?
        };

        for (direction, amount, account_type, _) in rows {
            let amt: Decimal = amount
                .parse()
                .map_err(|e| FinanceStoreError::Validation(format!("amount: {e}")))?;
            match direction.as_str() {
                "debit" => total_debit += amt,
                "credit" => total_credit += amt,
                _ => {}
            }
            // P&L 只认 revenue / expense。asset/liability/equity 是资产负债表腿，禁止
            // 用 direction 回落进收入/费用（否则现金分录会污染税表 gross/expenses）。
            // account_type 缺失：不计入 P&L（要求记账时带 type，见 ledger.record 入参）。
            match account_type.as_deref() {
                Some("revenue") => {
                    // 收入：贷增
                    if direction == "credit" {
                        gross += amt;
                    } else if direction == "debit" {
                        gross -= amt;
                    }
                }
                Some("expense") => {
                    if direction == "debit" {
                        expenses += amt;
                    } else if direction == "credit" {
                        expenses -= amt;
                    }
                }
                Some("asset") | Some("liability") | Some("equity") => {
                    // balance-sheet only — ignore for tax/P&L totals
                }
                Some(_) | None => {
                    // unknown / missing type: do not invent income/expense from direction
                }
            }
        }

        if gross < Decimal::ZERO {
            gross = Decimal::ZERO;
        }
        if expenses < Decimal::ZERO {
            expenses = Decimal::ZERO;
        }
        let net = gross - expenses;

        Ok(PeriodSummary {
            organization_id: self.organization_id.clone(),
            voucher_count: voucher_count.0,
            gross_income: gross.to_string(),
            expenses: expenses.to_string(),
            net: net.to_string(),
            total_debit: total_debit.to_string(),
            total_credit: total_credit.to_string(),
        })
    }
}
