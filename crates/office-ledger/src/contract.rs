//! 合同登记领域类型 + 状态机 + CRUD 骨架 + 关联发票/订单（A-9·复用 fapiao schema）。
//!
//! 合同元数据登记 + 合同↔发票/订单关联。DocuSeal 签署后置（本批次只登记 + 关联·
//! 签署文档引用 `docuseal_ref` / `signed_at` 字段预留·真签链路在后续批次接 DocuSeal）。

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::fapiao::{FapiaoError, FAPIAO_SCHEMA};

/// 合同方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractDirection {
    /// 销售（我方为卖方·下游通常关联销项发票）。
    Sales,
    /// 采购（我方为买方·下游通常关联进项发票）。
    Purchase,
    /// 其他。
    Other,
}

impl ContractDirection {
    /// 稳定字符串（落库值）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Sales => "sales",
            Self::Purchase => "purchase",
            Self::Other => "other",
        }
    }

    /// 从落库字符串解析。
    pub fn parse(s: &str) -> Result<Self, FapiaoError> {
        match s {
            "sales" => Ok(Self::Sales),
            "purchase" => Ok(Self::Purchase),
            "other" => Ok(Self::Other),
            other => Err(FapiaoError::Validation(format!(
                "invalid contract direction: {other}"
            ))),
        }
    }
}

/// 合同状态机：draft → pending_sign → active →（completed / terminated）。
///
/// - draft：草稿（未送签）。
/// - pending_sign：已送 DocuSeal 待签（本批次预留·签署后置）。
/// - active：已生效（双方签署完成 / 手工标记生效）。
/// - completed：履约完成（终态）。
/// - terminated：提前终止 / 作废（终态）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractStatus {
    Draft,
    PendingSign,
    Active,
    Completed,
    Terminated,
}

impl ContractStatus {
    /// 稳定字符串（落库值）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::PendingSign => "pending_sign",
            Self::Active => "active",
            Self::Completed => "completed",
            Self::Terminated => "terminated",
        }
    }

    /// 从落库字符串解析。
    pub fn parse(s: &str) -> Result<Self, FapiaoError> {
        match s {
            "draft" => Ok(Self::Draft),
            "pending_sign" => Ok(Self::PendingSign),
            "active" => Ok(Self::Active),
            "completed" => Ok(Self::Completed),
            "terminated" => Ok(Self::Terminated),
            other => Err(FapiaoError::Validation(format!(
                "invalid contract status: {other}"
            ))),
        }
    }

    /// 是否终态。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Terminated)
    }

    /// 状态流转合法性。
    ///
    /// 合法：draft→pending_sign / draft→active / pending_sign→active /
    /// active→completed / (draft|pending_sign|active)→terminated。终态不可再转。
    pub fn can_transition_to(&self, to: ContractStatus) -> bool {
        use ContractStatus::*;
        match (self, to) {
            (Draft, PendingSign) | (Draft, Active) => true,
            (PendingSign, Active) => true,
            (Active, Completed) => true,
            (Draft, Terminated) | (PendingSign, Terminated) | (Active, Terminated) => true,
            _ => false,
        }
    }
}

/// 合同关联对象类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractRefKind {
    /// 关联发票（ref_id = fapiao.invoices.invoice_id）。
    Invoice,
    /// 关联订单（ref_id = 外部订单号）。
    Order,
    /// 关联财务凭证（ref_id = finance.vouchers.voucher_id）。
    Voucher,
}

impl ContractRefKind {
    /// 稳定字符串（落库值）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Invoice => "invoice",
            Self::Order => "order",
            Self::Voucher => "voucher",
        }
    }

    /// 从落库字符串解析。
    pub fn parse(s: &str) -> Result<Self, FapiaoError> {
        match s {
            "invoice" => Ok(Self::Invoice),
            "order" => Ok(Self::Order),
            "voucher" => Ok(Self::Voucher),
            other => Err(FapiaoError::Validation(format!(
                "invalid contract ref kind: {other}"
            ))),
        }
    }
}

/// 合同登记记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Contract {
    pub contract_id: String,
    pub organization_id: String,
    pub contract_no: Option<String>,
    pub title: String,
    pub direction: ContractDirection,
    pub counterparty_name: String,
    pub counterparty_tax_no: Option<String>,
    pub status: ContractStatus,
    pub amount: Decimal,
    pub currency: String,
    pub effective_date: Option<NaiveDate>,
    pub expiry_date: Option<NaiveDate>,
    /// DocuSeal 签署文档引用（签署后置·本批次 None）。
    pub docuseal_ref: Option<String>,
    pub signed_at: Option<DateTime<Utc>>,
    pub remark: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建合同入参（id/时间戳/状态由 store 生成·状态固定起 Draft）。
#[derive(Debug, Clone)]
pub struct NewContract {
    pub contract_no: Option<String>,
    pub title: String,
    pub direction: ContractDirection,
    pub counterparty_name: String,
    pub counterparty_tax_no: Option<String>,
    pub amount: Decimal,
    pub currency: String,
    pub effective_date: Option<NaiveDate>,
    pub expiry_date: Option<NaiveDate>,
    pub remark: Option<String>,
}

/// 合同↔发票/订单 关联记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContractLink {
    pub link_id: String,
    pub contract_id: String,
    pub organization_id: String,
    pub ref_kind: ContractRefKind,
    pub ref_id: String,
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// 合同登记 store（持有内置 PG 池 + 实例上下文·与 fapiao 同库同 schema）。
#[derive(Clone)]
pub struct ContractStore {
    pool: PgPool,
    organization_id: String,
}

impl ContractStore {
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

    /// 幂等建合同相关表（与 migrations/0002 一致·首启自建·空库零数据）。
    /// 依赖 fapiao schema 已存在（[`crate::FapiaoStore::ensure_schema`] 先建）。
    pub async fn ensure_schema(&self) -> Result<(), FapiaoError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {FAPIAO_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {FAPIAO_SCHEMA}.contracts (
                contract_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                contract_no TEXT,
                title TEXT NOT NULL,
                direction TEXT NOT NULL DEFAULT 'other',
                counterparty_name TEXT NOT NULL,
                counterparty_tax_no TEXT,
                status TEXT NOT NULL DEFAULT 'draft',
                amount NUMERIC(18,2) NOT NULL DEFAULT 0,
                currency TEXT NOT NULL DEFAULT 'CNY',
                effective_date DATE,
                expiry_date DATE,
                docuseal_ref TEXT,
                signed_at TIMESTAMPTZ,
                remark TEXT,
                metadata JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {FAPIAO_SCHEMA}.contract_links (
                link_id TEXT PRIMARY KEY,
                contract_id TEXT NOT NULL REFERENCES {FAPIAO_SCHEMA}.contracts(contract_id) ON DELETE CASCADE,
                organization_id TEXT NOT NULL,
                ref_kind TEXT NOT NULL,
                ref_id TEXT NOT NULL,
                note TEXT,
                created_at TIMESTAMPTZ NOT NULL,
                UNIQUE (contract_id, ref_kind, ref_id)
            )"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 登记一份草稿合同。
    pub async fn create_contract(&self, new: NewContract) -> Result<Contract, FapiaoError> {
        if new.title.trim().is_empty() {
            return Err(FapiaoError::Validation("title must not be empty".into()));
        }
        if new.counterparty_name.trim().is_empty() {
            return Err(FapiaoError::Validation(
                "counterparty_name must not be empty".into(),
            ));
        }
        let now = Utc::now();
        let contract_id = format!("ctr-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {FAPIAO_SCHEMA}.contracts
                (contract_id, organization_id, contract_no, title, direction,
                 counterparty_name, counterparty_tax_no, status, amount, currency,
                 effective_date, expiry_date, remark, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)"
        ))
        .bind(&contract_id)
        .bind(&self.organization_id)
        .bind(&new.contract_no)
        .bind(&new.title)
        .bind(new.direction.as_str())
        .bind(&new.counterparty_name)
        .bind(&new.counterparty_tax_no)
        .bind(ContractStatus::Draft.as_str())
        .bind(new.amount)
        .bind(&new.currency)
        .bind(new.effective_date)
        .bind(new.expiry_date)
        .bind(&new.remark)
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await?;

        Ok(Contract {
            contract_id,
            organization_id: self.organization_id.clone(),
            contract_no: new.contract_no,
            title: new.title,
            direction: new.direction,
            counterparty_name: new.counterparty_name,
            counterparty_tax_no: new.counterparty_tax_no,
            status: ContractStatus::Draft,
            amount: new.amount,
            currency: new.currency,
            effective_date: new.effective_date,
            expiry_date: new.expiry_date,
            docuseal_ref: None,
            signed_at: None,
            remark: new.remark,
            created_at: now,
            updated_at: now,
        })
    }

    /// 读一份合同（组织内·按 contract_id）。
    pub async fn get_contract(&self, contract_id: &str) -> Result<Contract, FapiaoError> {
        let row: Option<ContractRow> = sqlx::query_as(&format!(
            "SELECT contract_id, organization_id, contract_no, title, direction,
                    counterparty_name, counterparty_tax_no, status, amount, currency,
                    effective_date, expiry_date, docuseal_ref, signed_at, remark,
                    created_at, updated_at
             FROM {FAPIAO_SCHEMA}.contracts
             WHERE contract_id = $1 AND organization_id = $2"
        ))
        .bind(contract_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| FapiaoError::NotFound(contract_id.to_string()))?
            .into_domain()
    }

    /// 列出合同（组织内·可按状态过滤·按 created_at 倒序·limit）。
    pub async fn list_contracts(
        &self,
        status: Option<ContractStatus>,
        limit: i64,
    ) -> Result<Vec<Contract>, FapiaoError> {
        let rows: Vec<ContractRow> = match status {
            Some(st) => {
                sqlx::query_as(&format!(
                    "SELECT contract_id, organization_id, contract_no, title, direction,
                            counterparty_name, counterparty_tax_no, status, amount, currency,
                            effective_date, expiry_date, docuseal_ref, signed_at, remark,
                            created_at, updated_at
                     FROM {FAPIAO_SCHEMA}.contracts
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
                    "SELECT contract_id, organization_id, contract_no, title, direction,
                            counterparty_name, counterparty_tax_no, status, amount, currency,
                            effective_date, expiry_date, docuseal_ref, signed_at, remark,
                            created_at, updated_at
                     FROM {FAPIAO_SCHEMA}.contracts
                     WHERE organization_id = $1
                     ORDER BY created_at DESC LIMIT $2"
                ))
                .bind(&self.organization_id)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.into_iter().map(ContractRow::into_domain).collect()
    }

    /// 合同状态流转（校合法性·拦非法跳变）。
    pub async fn transition_status(
        &self,
        contract_id: &str,
        to: ContractStatus,
    ) -> Result<Contract, FapiaoError> {
        let current = self.get_contract(contract_id).await?;
        if !current.status.can_transition_to(to) {
            return Err(FapiaoError::IllegalTransition {
                from: current.status.as_str().to_string(),
                to: to.as_str().to_string(),
            });
        }
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {FAPIAO_SCHEMA}.contracts
             SET status = $1, updated_at = $2
             WHERE contract_id = $3 AND organization_id = $4"
        ))
        .bind(to.as_str())
        .bind(now)
        .bind(contract_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_contract(contract_id).await
    }

    /// 关联一张发票 / 一笔订单到合同（幂等·同 (contract,kind,ref) 重复忽略）。
    pub async fn link_ref(
        &self,
        contract_id: &str,
        ref_kind: ContractRefKind,
        ref_id: &str,
        note: Option<&str>,
    ) -> Result<ContractLink, FapiaoError> {
        if ref_id.trim().is_empty() {
            return Err(FapiaoError::Validation("ref_id must not be empty".into()));
        }
        // 确认合同存在于本组织。
        let _ = self.get_contract(contract_id).await?;
        let now = Utc::now();
        let link_id = format!("ctrl-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {FAPIAO_SCHEMA}.contract_links
                (link_id, contract_id, organization_id, ref_kind, ref_id, note, created_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7)
             ON CONFLICT (contract_id, ref_kind, ref_id) DO NOTHING"
        ))
        .bind(&link_id)
        .bind(contract_id)
        .bind(&self.organization_id)
        .bind(ref_kind.as_str())
        .bind(ref_id)
        .bind(note)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(ContractLink {
            link_id,
            contract_id: contract_id.to_string(),
            organization_id: self.organization_id.clone(),
            ref_kind,
            ref_id: ref_id.to_string(),
            note: note.map(str::to_string),
            created_at: now,
        })
    }

    /// 列出某合同关联的发票/订单（按 created_at 升序）。
    pub async fn list_links(&self, contract_id: &str) -> Result<Vec<ContractLink>, FapiaoError> {
        let rows: Vec<ContractLinkRow> = sqlx::query_as(&format!(
            "SELECT link_id, contract_id, organization_id, ref_kind, ref_id, note, created_at
             FROM {FAPIAO_SCHEMA}.contract_links
             WHERE contract_id = $1 AND organization_id = $2
             ORDER BY created_at ASC"
        ))
        .bind(contract_id)
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(ContractLinkRow::into_domain).collect()
    }
}

/// sqlx 行映射（合同·状态/方向以字符串读后再解析）。
#[derive(sqlx::FromRow)]
struct ContractRow {
    contract_id: String,
    organization_id: String,
    contract_no: Option<String>,
    title: String,
    direction: String,
    counterparty_name: String,
    counterparty_tax_no: Option<String>,
    status: String,
    amount: Decimal,
    currency: String,
    effective_date: Option<NaiveDate>,
    expiry_date: Option<NaiveDate>,
    docuseal_ref: Option<String>,
    signed_at: Option<DateTime<Utc>>,
    remark: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl ContractRow {
    fn into_domain(self) -> Result<Contract, FapiaoError> {
        Ok(Contract {
            contract_id: self.contract_id,
            organization_id: self.organization_id,
            contract_no: self.contract_no,
            title: self.title,
            direction: ContractDirection::parse(&self.direction)?,
            counterparty_name: self.counterparty_name,
            counterparty_tax_no: self.counterparty_tax_no,
            status: ContractStatus::parse(&self.status)?,
            amount: self.amount,
            currency: self.currency,
            effective_date: self.effective_date,
            expiry_date: self.expiry_date,
            docuseal_ref: self.docuseal_ref,
            signed_at: self.signed_at,
            remark: self.remark,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

/// sqlx 行映射（合同关联）。
#[derive(sqlx::FromRow)]
struct ContractLinkRow {
    link_id: String,
    contract_id: String,
    organization_id: String,
    ref_kind: String,
    ref_id: String,
    note: Option<String>,
    created_at: DateTime<Utc>,
}

impl ContractLinkRow {
    fn into_domain(self) -> Result<ContractLink, FapiaoError> {
        Ok(ContractLink {
            link_id: self.link_id,
            contract_id: self.contract_id,
            organization_id: self.organization_id,
            ref_kind: ContractRefKind::parse(&self.ref_kind)?,
            ref_id: self.ref_id,
            note: self.note,
            created_at: self.created_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direction_and_status_roundtrip() {
        for d in [
            ContractDirection::Sales,
            ContractDirection::Purchase,
            ContractDirection::Other,
        ] {
            assert_eq!(ContractDirection::parse(d.as_str()).unwrap(), d);
        }
        assert!(ContractDirection::parse("bogus").is_err());
        for s in [
            ContractStatus::Draft,
            ContractStatus::PendingSign,
            ContractStatus::Active,
            ContractStatus::Completed,
            ContractStatus::Terminated,
        ] {
            assert_eq!(ContractStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(ContractStatus::parse("nope").is_err());
    }

    #[test]
    fn ref_kind_roundtrip() {
        for k in [ContractRefKind::Invoice, ContractRefKind::Order] {
            assert_eq!(ContractRefKind::parse(k.as_str()).unwrap(), k);
        }
        assert!(ContractRefKind::parse("xx").is_err());
    }

    #[test]
    fn contract_status_transitions_legal_and_illegal() {
        use ContractStatus::*;
        // 合法
        assert!(Draft.can_transition_to(PendingSign));
        assert!(Draft.can_transition_to(Active));
        assert!(PendingSign.can_transition_to(Active));
        assert!(Active.can_transition_to(Completed));
        assert!(Draft.can_transition_to(Terminated));
        assert!(Active.can_transition_to(Terminated));
        // 非法：跳级 / 倒退 / 终态再转
        assert!(!Draft.can_transition_to(Completed));
        assert!(!Completed.can_transition_to(Active));
        assert!(!Terminated.can_transition_to(Active));
        assert!(!Active.can_transition_to(Draft));
        assert!(Completed.is_terminal());
        assert!(Terminated.is_terminal());
        assert!(!Active.is_terminal());
    }

    /// 集成：合同登记 + 关联发票/订单（CONTRACT_DATABASE_URL 未设时 graceful skip）。
    #[tokio::test]
    async fn integration_contract_create_link_list() {
        use sqlx::postgres::PgPoolOptions;
        let url = match std::env::var("CONTRACT_DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_contract_create_link_list] CONTRACT_DATABASE_URL not set — skipping");
                return;
            }
        };
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .expect("connect");
        let store = ContractStore::with_organization(pool, "org-test");
        store.ensure_schema().await.expect("ensure_schema");
        store.ensure_schema().await.expect("ensure_schema idempotent");

        let ctr = store
            .create_contract(NewContract {
                contract_no: Some("HT-2026-001".into()),
                title: "技术服务框架合同".into(),
                direction: ContractDirection::Sales,
                counterparty_name: "买方公司".into(),
                counterparty_tax_no: Some("91110000XX".into()),
                amount: Decimal::new(11300, 2),
                currency: "CNY".into(),
                effective_date: None,
                expiry_date: None,
                remark: None,
            })
            .await
            .expect("create");
        assert_eq!(ctr.status, ContractStatus::Draft);

        let active = store
            .transition_status(&ctr.contract_id, ContractStatus::Active)
            .await
            .expect("activate");
        assert_eq!(active.status, ContractStatus::Active);

        // 关联发票 + 订单
        store
            .link_ref(&ctr.contract_id, ContractRefKind::Invoice, "inv-abc", Some("首期发票"))
            .await
            .expect("link invoice");
        store
            .link_ref(&ctr.contract_id, ContractRefKind::Order, "ORD-001", None)
            .await
            .expect("link order");
        // 幂等：重复关联同发票不报错、不重复
        store
            .link_ref(&ctr.contract_id, ContractRefKind::Invoice, "inv-abc", None)
            .await
            .expect("idempotent link");

        let links = store.list_links(&ctr.contract_id).await.expect("links");
        assert_eq!(links.len(), 2);
    }
}
