//! 数电票领域类型 + 状态机 + CRUD 骨架（fapiao schema）。

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use office_suite_core::InstanceContext;

/// 票据库专用 PG schema 名（与 office/gating/memory 隔离·见施工方案 §4）。
pub const FAPIAO_SCHEMA: &str = "fapiao";

/// 票种。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvoiceKind {
    /// 增值税专用发票。
    Special,
    /// 增值税普通发票（数电）。
    Normal,
    /// 全电发票。
    Electronic,
}

impl InvoiceKind {
    /// 稳定字符串（落库值）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Special => "special",
            Self::Normal => "normal",
            Self::Electronic => "electronic",
        }
    }

    /// 从落库字符串解析。
    pub fn parse(s: &str) -> Result<Self, FapiaoError> {
        match s {
            "special" => Ok(Self::Special),
            "normal" => Ok(Self::Normal),
            "electronic" => Ok(Self::Electronic),
            other => Err(FapiaoError::InvalidKind(other.to_string())),
        }
    }
}

/// 发票状态机：draft → issued → delivered →（red_reversed 红冲）。任意非终态可 void 作废。
///
/// 红冲：对已开/已交付的蓝票开一张负数红票（[`Invoice::red_reversal_of`] 指向原票），
/// 原票转入 [`InvoiceStatus::RedReversed`]。红冲是新增红票 + 原票状态翻转，**不删原票数据**。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvoiceStatus {
    /// 草稿（未取号）。
    Draft,
    /// 已开具（取号成功）。
    Issued,
    /// 已交付受票方。
    Delivered,
    /// 已被红冲。
    RedReversed,
    /// 已作废。
    Void,
}

impl InvoiceStatus {
    /// 稳定字符串（落库值）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Issued => "issued",
            Self::Delivered => "delivered",
            Self::RedReversed => "red_reversed",
            Self::Void => "void",
        }
    }

    /// 从落库字符串解析。
    pub fn parse(s: &str) -> Result<Self, FapiaoError> {
        match s {
            "draft" => Ok(Self::Draft),
            "issued" => Ok(Self::Issued),
            "delivered" => Ok(Self::Delivered),
            "red_reversed" => Ok(Self::RedReversed),
            "void" => Ok(Self::Void),
            other => Err(FapiaoError::InvalidStatus(other.to_string())),
        }
    }

    /// 是否终态（不可再流转）。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::RedReversed | Self::Void)
    }

    /// 校验状态流转是否合法（拦非法跳变）。
    ///
    /// 合法：draft→issued / issued→delivered / (issued|delivered)→red_reversed /
    /// (draft|issued|delivered)→void。终态不可再转。
    pub fn can_transition_to(&self, to: InvoiceStatus) -> bool {
        use InvoiceStatus::*;
        match (self, to) {
            (Draft, Issued) => true,
            (Issued, Delivered) => true,
            (Issued, RedReversed) | (Delivered, RedReversed) => true,
            (Draft, Void) | (Issued, Void) | (Delivered, Void) => true,
            _ => false,
        }
    }
}

/// 票据库错误。
#[derive(Debug, Error)]
pub enum FapiaoError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("invoice not found: {0}")]
    NotFound(String),
    #[error("invalid invoice kind: {0}")]
    InvalidKind(String),
    #[error("invalid invoice status: {0}")]
    InvalidStatus(String),
    #[error("illegal status transition: {from} -> {to}")]
    IllegalTransition { from: String, to: String },
    #[error("validation: {0}")]
    Validation(String),
}

/// 发票头（数电票一行）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Invoice {
    pub invoice_id: String,
    pub organization_id: String,
    pub invoice_kind: InvoiceKind,
    pub invoice_number: Option<String>,
    pub invoice_code: Option<String>,
    pub status: InvoiceStatus,
    pub buyer_name: String,
    pub buyer_tax_no: Option<String>,
    pub seller_name: String,
    pub seller_tax_no: Option<String>,
    pub amount_without_tax: Decimal,
    pub tax_amount: Decimal,
    pub total_amount: Decimal,
    pub currency: String,
    /// 红冲指向的原蓝票 invoice_id（本票是红票时非空）。
    pub red_reversal_of: Option<String>,
    pub red_info_no: Option<String>,
    pub remark: Option<String>,
    pub issued_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建发票头入参（id/时间戳/状态由 store 生成·状态固定起 Draft）。
#[derive(Debug, Clone)]
pub struct NewInvoice {
    pub invoice_kind: InvoiceKind,
    pub buyer_name: String,
    pub buyer_tax_no: Option<String>,
    pub seller_name: String,
    pub seller_tax_no: Option<String>,
    pub amount_without_tax: Decimal,
    pub tax_amount: Decimal,
    pub total_amount: Decimal,
    pub currency: String,
    pub remark: Option<String>,
}

/// 发票明细行。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvoiceLine {
    pub line_id: String,
    pub invoice_id: String,
    pub line_no: i32,
    pub item_name: String,
    pub tax_category_code: Option<String>,
    pub quantity: Decimal,
    pub unit_price: Decimal,
    pub amount_without_tax: Decimal,
    pub tax_rate: Decimal,
    pub tax_amount: Decimal,
}

/// 新建明细行入参。
#[derive(Debug, Clone)]
pub struct NewInvoiceLine {
    pub line_no: i32,
    pub item_name: String,
    pub tax_category_code: Option<String>,
    pub quantity: Decimal,
    pub unit_price: Decimal,
    pub amount_without_tax: Decimal,
    pub tax_rate: Decimal,
    pub tax_amount: Decimal,
}

/// 票据库 store（持有内置 PG 池 + 实例上下文·单租户组织号常量）。
#[derive(Clone)]
pub struct FapiaoStore {
    pool: PgPool,
    organization_id: String,
}

impl FapiaoStore {
    /// 用现成内置 PG 池 + 实例上下文构造（单租户·组织号取自 InstanceContext）。
    pub fn new(pool: PgPool, ctx: &InstanceContext) -> Self {
        Self {
            pool,
            organization_id: ctx.organization_id().to_string(),
        }
    }

    /// 用现成池 + 显式组织号构造（测试 / 无 ctx 场景）。
    pub fn with_organization(pool: PgPool, organization_id: impl Into<String>) -> Self {
        Self {
            pool,
            organization_id: organization_id.into(),
        }
    }

    /// 幂等建 fapiao schema + 表（与 migrations/0001 一致·首启自建·空库零数据）。
    pub async fn ensure_schema(&self) -> Result<(), FapiaoError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {FAPIAO_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {FAPIAO_SCHEMA}.invoices (
                invoice_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                invoice_kind TEXT NOT NULL,
                invoice_number TEXT,
                invoice_code TEXT,
                status TEXT NOT NULL DEFAULT 'draft',
                buyer_name TEXT NOT NULL,
                buyer_tax_no TEXT,
                buyer_address_phone TEXT,
                buyer_bank_account TEXT,
                seller_name TEXT NOT NULL,
                seller_tax_no TEXT,
                seller_address_phone TEXT,
                seller_bank_account TEXT,
                amount_without_tax NUMERIC(18,2) NOT NULL DEFAULT 0,
                tax_amount NUMERIC(18,2) NOT NULL DEFAULT 0,
                total_amount NUMERIC(18,2) NOT NULL DEFAULT 0,
                currency TEXT NOT NULL DEFAULT 'CNY',
                red_reversal_of TEXT REFERENCES {FAPIAO_SCHEMA}.invoices(invoice_id) ON DELETE SET NULL,
                red_info_no TEXT,
                remark TEXT,
                metadata JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                issued_at TIMESTAMPTZ,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {FAPIAO_SCHEMA}.invoice_lines (
                line_id TEXT PRIMARY KEY,
                invoice_id TEXT NOT NULL REFERENCES {FAPIAO_SCHEMA}.invoices(invoice_id) ON DELETE CASCADE,
                line_no INTEGER NOT NULL,
                item_name TEXT NOT NULL,
                tax_category_code TEXT,
                specification TEXT,
                unit TEXT,
                quantity NUMERIC(18,6) NOT NULL DEFAULT 0,
                unit_price NUMERIC(18,6) NOT NULL DEFAULT 0,
                amount_without_tax NUMERIC(18,2) NOT NULL DEFAULT 0,
                tax_rate NUMERIC(6,4) NOT NULL DEFAULT 0,
                tax_amount NUMERIC(18,2) NOT NULL DEFAULT 0,
                metadata JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (invoice_id, line_no)
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {FAPIAO_SCHEMA}.invoice_status_events (
                event_id TEXT PRIMARY KEY,
                invoice_id TEXT NOT NULL REFERENCES {FAPIAO_SCHEMA}.invoices(invoice_id) ON DELETE CASCADE,
                organization_id TEXT NOT NULL,
                from_status TEXT,
                to_status TEXT NOT NULL,
                actor TEXT NOT NULL,
                note TEXT,
                metadata JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                created_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 创建一张草稿发票（含明细行·状态固定起 Draft）。
    pub async fn create_invoice(
        &self,
        new: NewInvoice,
        lines: Vec<NewInvoiceLine>,
    ) -> Result<Invoice, FapiaoError> {
        if new.buyer_name.trim().is_empty() {
            return Err(FapiaoError::Validation("buyer_name must not be empty".into()));
        }
        if new.seller_name.trim().is_empty() {
            return Err(FapiaoError::Validation(
                "seller_name must not be empty".into(),
            ));
        }
        let now = Utc::now();
        let invoice_id = format!("inv-{}", Uuid::new_v4());
        let mut tx = self.pool.begin().await?;
        sqlx::query(&format!(
            "INSERT INTO {FAPIAO_SCHEMA}.invoices
                (invoice_id, organization_id, invoice_kind, status,
                 buyer_name, buyer_tax_no, seller_name, seller_tax_no,
                 amount_without_tax, tax_amount, total_amount, currency,
                 remark, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)"
        ))
        .bind(&invoice_id)
        .bind(&self.organization_id)
        .bind(new.invoice_kind.as_str())
        .bind(InvoiceStatus::Draft.as_str())
        .bind(&new.buyer_name)
        .bind(&new.buyer_tax_no)
        .bind(&new.seller_name)
        .bind(&new.seller_tax_no)
        .bind(new.amount_without_tax)
        .bind(new.tax_amount)
        .bind(new.total_amount)
        .bind(&new.currency)
        .bind(&new.remark)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?;

        for line in &lines {
            let line_id = format!("invl-{}", Uuid::new_v4());
            sqlx::query(&format!(
                "INSERT INTO {FAPIAO_SCHEMA}.invoice_lines
                    (line_id, invoice_id, line_no, item_name, tax_category_code,
                     quantity, unit_price, amount_without_tax, tax_rate, tax_amount,
                     created_at, updated_at)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)"
            ))
            .bind(&line_id)
            .bind(&invoice_id)
            .bind(line.line_no)
            .bind(&line.item_name)
            .bind(&line.tax_category_code)
            .bind(line.quantity)
            .bind(line.unit_price)
            .bind(line.amount_without_tax)
            .bind(line.tax_rate)
            .bind(line.tax_amount)
            .bind(now)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;

        Ok(Invoice {
            invoice_id,
            organization_id: self.organization_id.clone(),
            invoice_kind: new.invoice_kind,
            invoice_number: None,
            invoice_code: None,
            status: InvoiceStatus::Draft,
            buyer_name: new.buyer_name,
            buyer_tax_no: new.buyer_tax_no,
            seller_name: new.seller_name,
            seller_tax_no: new.seller_tax_no,
            amount_without_tax: new.amount_without_tax,
            tax_amount: new.tax_amount,
            total_amount: new.total_amount,
            currency: new.currency,
            red_reversal_of: None,
            red_info_no: None,
            remark: new.remark,
            issued_at: None,
            created_at: now,
            updated_at: now,
        })
    }

    /// 读一张发票头（组织内·按 invoice_id）。
    pub async fn get_invoice(&self, invoice_id: &str) -> Result<Invoice, FapiaoError> {
        let row: Option<InvoiceRow> = sqlx::query_as(&format!(
            "SELECT invoice_id, organization_id, invoice_kind, invoice_number, invoice_code,
                    status, buyer_name, buyer_tax_no, seller_name, seller_tax_no,
                    amount_without_tax, tax_amount, total_amount, currency,
                    red_reversal_of, red_info_no, remark, issued_at, created_at, updated_at
             FROM {FAPIAO_SCHEMA}.invoices
             WHERE invoice_id = $1 AND organization_id = $2"
        ))
        .bind(invoice_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| FapiaoError::NotFound(invoice_id.to_string()))?
            .into_domain()
    }

    /// 列出某状态发票（组织内·按 created_at 倒序·limit）。
    pub async fn list_invoices(
        &self,
        status: Option<InvoiceStatus>,
        limit: i64,
    ) -> Result<Vec<Invoice>, FapiaoError> {
        let rows: Vec<InvoiceRow> = match status {
            Some(st) => {
                sqlx::query_as(&format!(
                    "SELECT invoice_id, organization_id, invoice_kind, invoice_number, invoice_code,
                            status, buyer_name, buyer_tax_no, seller_name, seller_tax_no,
                            amount_without_tax, tax_amount, total_amount, currency,
                            red_reversal_of, red_info_no, remark, issued_at, created_at, updated_at
                     FROM {FAPIAO_SCHEMA}.invoices
                     WHERE organization_id = $1 AND status = $2
                     ORDER BY created_at DESC LIMIT $3"
                ))
                .bind(&self.organization_id)
                .bind(st.as_str())
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(&format!(
                    "SELECT invoice_id, organization_id, invoice_kind, invoice_number, invoice_code,
                            status, buyer_name, buyer_tax_no, seller_name, seller_tax_no,
                            amount_without_tax, tax_amount, total_amount, currency,
                            red_reversal_of, red_info_no, remark, issued_at, created_at, updated_at
                     FROM {FAPIAO_SCHEMA}.invoices
                     WHERE organization_id = $1
                     ORDER BY created_at DESC LIMIT $2"
                ))
                .bind(&self.organization_id)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.into_iter().map(InvoiceRow::into_domain).collect()
    }

    /// 状态流转（校合法性 + 写状态事件·拦非法跳变）。
    pub async fn transition_status(
        &self,
        invoice_id: &str,
        to: InvoiceStatus,
        actor: &str,
        note: Option<&str>,
    ) -> Result<Invoice, FapiaoError> {
        let current = self.get_invoice(invoice_id).await?;
        if !current.status.can_transition_to(to) {
            return Err(FapiaoError::IllegalTransition {
                from: current.status.as_str().to_string(),
                to: to.as_str().to_string(),
            });
        }
        let now = Utc::now();
        let mut tx = self.pool.begin().await?;
        // issued 落 issued_at；其余只动 status。
        sqlx::query(&format!(
            "UPDATE {FAPIAO_SCHEMA}.invoices
             SET status = $1, updated_at = $2,
                 issued_at = CASE WHEN $1 = 'issued' AND issued_at IS NULL THEN $2 ELSE issued_at END
             WHERE invoice_id = $3 AND organization_id = $4"
        ))
        .bind(to.as_str())
        .bind(now)
        .bind(invoice_id)
        .bind(&self.organization_id)
        .execute(&mut *tx)
        .await?;
        let event_id = format!("invse-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {FAPIAO_SCHEMA}.invoice_status_events
                (event_id, invoice_id, organization_id, from_status, to_status, actor, note, created_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)"
        ))
        .bind(&event_id)
        .bind(invoice_id)
        .bind(&self.organization_id)
        .bind(current.status.as_str())
        .bind(to.as_str())
        .bind(actor)
        .bind(note)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        self.get_invoice(invoice_id).await
    }

    /// 列出某发票的明细行（按 line_no 升序）。
    pub async fn list_lines(&self, invoice_id: &str) -> Result<Vec<InvoiceLine>, FapiaoError> {
        let rows: Vec<InvoiceLineRow> = sqlx::query_as(&format!(
            "SELECT line_id, invoice_id, line_no, item_name, tax_category_code,
                    quantity, unit_price, amount_without_tax, tax_rate, tax_amount
             FROM {FAPIAO_SCHEMA}.invoice_lines
             WHERE invoice_id = $1
             ORDER BY line_no ASC"
        ))
        .bind(invoice_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(InvoiceLineRow::into_domain).collect())
    }
}

/// sqlx 行映射（发票头·状态/票种以字符串读后再解析）。
#[derive(sqlx::FromRow)]
struct InvoiceRow {
    invoice_id: String,
    organization_id: String,
    invoice_kind: String,
    invoice_number: Option<String>,
    invoice_code: Option<String>,
    status: String,
    buyer_name: String,
    buyer_tax_no: Option<String>,
    seller_name: String,
    seller_tax_no: Option<String>,
    amount_without_tax: Decimal,
    tax_amount: Decimal,
    total_amount: Decimal,
    currency: String,
    red_reversal_of: Option<String>,
    red_info_no: Option<String>,
    remark: Option<String>,
    issued_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl InvoiceRow {
    fn into_domain(self) -> Result<Invoice, FapiaoError> {
        Ok(Invoice {
            invoice_id: self.invoice_id,
            organization_id: self.organization_id,
            invoice_kind: InvoiceKind::parse(&self.invoice_kind)?,
            invoice_number: self.invoice_number,
            invoice_code: self.invoice_code,
            status: InvoiceStatus::parse(&self.status)?,
            buyer_name: self.buyer_name,
            buyer_tax_no: self.buyer_tax_no,
            seller_name: self.seller_name,
            seller_tax_no: self.seller_tax_no,
            amount_without_tax: self.amount_without_tax,
            tax_amount: self.tax_amount,
            total_amount: self.total_amount,
            currency: self.currency,
            red_reversal_of: self.red_reversal_of,
            red_info_no: self.red_info_no,
            remark: self.remark,
            issued_at: self.issued_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

/// sqlx 行映射（明细行）。
#[derive(sqlx::FromRow)]
struct InvoiceLineRow {
    line_id: String,
    invoice_id: String,
    line_no: i32,
    item_name: String,
    tax_category_code: Option<String>,
    quantity: Decimal,
    unit_price: Decimal,
    amount_without_tax: Decimal,
    tax_rate: Decimal,
    tax_amount: Decimal,
}

impl InvoiceLineRow {
    fn into_domain(self) -> InvoiceLine {
        InvoiceLine {
            line_id: self.line_id,
            invoice_id: self.invoice_id,
            line_no: self.line_no,
            item_name: self.item_name,
            tax_category_code: self.tax_category_code,
            quantity: self.quantity,
            unit_price: self.unit_price,
            amount_without_tax: self.amount_without_tax,
            tax_rate: self.tax_rate,
            tax_amount: self.tax_amount,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::postgres::PgPoolOptions;

    #[test]
    fn invoice_kind_roundtrip() {
        for k in [InvoiceKind::Special, InvoiceKind::Normal, InvoiceKind::Electronic] {
            assert_eq!(InvoiceKind::parse(k.as_str()).unwrap(), k);
        }
        assert!(InvoiceKind::parse("bogus").is_err());
    }

    #[test]
    fn invoice_status_roundtrip() {
        for s in [
            InvoiceStatus::Draft,
            InvoiceStatus::Issued,
            InvoiceStatus::Delivered,
            InvoiceStatus::RedReversed,
            InvoiceStatus::Void,
        ] {
            assert_eq!(InvoiceStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(InvoiceStatus::parse("nope").is_err());
    }

    #[test]
    fn status_transition_legal_paths() {
        use InvoiceStatus::*;
        assert!(Draft.can_transition_to(Issued));
        assert!(Issued.can_transition_to(Delivered));
        assert!(Issued.can_transition_to(RedReversed));
        assert!(Delivered.can_transition_to(RedReversed));
        assert!(Draft.can_transition_to(Void));
        assert!(Issued.can_transition_to(Void));
        assert!(Delivered.can_transition_to(Void));
    }

    #[test]
    fn status_transition_illegal_paths_rejected() {
        use InvoiceStatus::*;
        // 跳级 / 倒退 / 终态再转一律拒。
        assert!(!Draft.can_transition_to(Delivered));
        assert!(!Draft.can_transition_to(RedReversed));
        assert!(!Delivered.can_transition_to(Issued));
        assert!(!RedReversed.can_transition_to(Void));
        assert!(!Void.can_transition_to(Issued));
        assert!(RedReversed.is_terminal());
        assert!(Void.is_terminal());
        assert!(!Issued.is_terminal());
    }

    /// 集成 CRUD：FAPIAO_DATABASE_URL 未设时 graceful skip（不标 ignore·宇 Linux 真测）。
    #[tokio::test]
    async fn integration_create_get_transition_lines() {
        let url = match std::env::var("FAPIAO_DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_create_get_transition_lines] FAPIAO_DATABASE_URL not set — skipping");
                return;
            }
        };
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .expect("connect");
        let store = FapiaoStore::with_organization(pool, "org-test");
        store.ensure_schema().await.expect("ensure_schema");
        store.ensure_schema().await.expect("ensure_schema idempotent");

        let new = NewInvoice {
            invoice_kind: InvoiceKind::Electronic,
            buyer_name: "买方公司".into(),
            buyer_tax_no: Some("91110000XX".into()),
            seller_name: "我方公司".into(),
            seller_tax_no: Some("91110000YY".into()),
            amount_without_tax: Decimal::new(10000, 2),
            tax_amount: Decimal::new(1300, 2),
            total_amount: Decimal::new(11300, 2),
            currency: "CNY".into(),
            remark: None,
        };
        let line = NewInvoiceLine {
            line_no: 1,
            item_name: "技术服务费".into(),
            tax_category_code: Some("3040201".into()),
            quantity: Decimal::new(1, 0),
            unit_price: Decimal::new(10000, 2),
            amount_without_tax: Decimal::new(10000, 2),
            tax_rate: Decimal::new(1300, 4),
            tax_amount: Decimal::new(1300, 2),
        };
        let inv = store.create_invoice(new, vec![line]).await.expect("create");
        assert_eq!(inv.status, InvoiceStatus::Draft);

        let fetched = store.get_invoice(&inv.invoice_id).await.expect("get");
        assert_eq!(fetched.invoice_id, inv.invoice_id);
        assert_eq!(fetched.invoice_kind, InvoiceKind::Electronic);

        let lines = store.list_lines(&inv.invoice_id).await.expect("lines");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].item_name, "技术服务费");

        // 合法流转 draft → issued
        let issued = store
            .transition_status(&inv.invoice_id, InvoiceStatus::Issued, "person:tester", Some("开具"))
            .await
            .expect("transition");
        assert_eq!(issued.status, InvoiceStatus::Issued);
        assert!(issued.issued_at.is_some());

        // 非法流转 issued → draft 被拦
        let err = store
            .transition_status(&inv.invoice_id, InvoiceStatus::Draft, "person:tester", None)
            .await
            .unwrap_err();
        assert!(matches!(err, FapiaoError::IllegalTransition { .. }));

        let listed = store
            .list_invoices(Some(InvoiceStatus::Issued), 10)
            .await
            .expect("list");
        assert!(listed.iter().any(|i| i.invoice_id == inv.invoice_id));
    }
}
