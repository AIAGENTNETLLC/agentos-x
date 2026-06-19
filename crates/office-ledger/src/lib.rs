//! office-ledger — AgentOS X 办公套件 · 票据库（批次2 A-4）。
//!
//! 数电票（数字电子发票）结构化存内置 PG `fapiao` schema：发票头 / 明细行 / 状态机 / 红冲关联。
//! 复用 [`office_suite_core::InstanceContext`]（单租户组织号常量）+ 内置 PG（`sqlx::query`
//! 运行时检查·禁 `query!` 编译期宏·对齐 pg_embedded 风格）。
//!
//! # 边界
//! 本批次出**表结构 + CRUD 骨架 + migration**；具体开票/收票/红冲业务链路（税收分类校验、
//! 红字信息确认单、数电票号码取号、与税局接口对接）在批次3。表结构趁 0 数据一次做对（施工方案 §4）。
//!
//! # schema 策略
//! 独立 `fapiao` schema（同内置 PG 进程·与 office/gating/memory 隔离）。首启幂等自建
//! （[`fapiao::FapiaoStore::ensure_schema`]·与 `migrations/0001_fapiao_schema.sql` 一致）。

pub mod capability;
pub mod contract;
pub mod fapiao;

pub use capability::register_contract_capabilities;

pub use contract::{
    Contract, ContractDirection, ContractLink, ContractRefKind, ContractStatus, ContractStore,
    NewContract,
};
pub use fapiao::{
    FapiaoError, FapiaoStore, Invoice, InvoiceKind, InvoiceLine, InvoiceStatus,
    NewInvoice, NewInvoiceLine, FAPIAO_SCHEMA,
};

// ── capability dispatch ───────────────────────────────────────────────────────

/// 合同 capability 路由入口（本模块只含合同·fapiao 能力由 office-fapiao 注册·不在此处）。
///
/// args 结构：
/// - `office.contract.create`：`{"title":str, "direction":"sales"|"purchase"|"other", "counterparty_name":str, "amount":str(数值), "currency":str, "contract_no"?:str, "counterparty_tax_no"?:str, "effective_date"?:str(YYYY-MM-DD), "expiry_date"?:str(YYYY-MM-DD), "remark"?:str}`
/// - `office.contract.status.update`：`{"contract_id":str, "to":"draft"|"pending_sign"|"active"|"completed"|"terminated"}`
/// - `office.contract.link`：`{"contract_id":str, "ref_kind":"invoice"|"order", "ref_id":str, "note"?:str}`
/// - `office.contract.query`：`{"contract_id"?:str, "status"?:str, "limit"?:i64}`（contract_id 优先·其余 list）
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &office_suite_core::InstanceContext,
    backend: &office_suite_core::OfficePgBackend,
) -> Result<serde_json::Value, office_suite_core::OfficeDispatchError> {
    use capability::capability_ids as ids;
    use contract::{ContractDirection, ContractRefKind, ContractStatus, NewContract};
    use office_suite_core::OfficeDispatchError;

    let pool = backend.pool().clone();
    let store = ContractStore::new(pool, ctx);

    match cap_id {
        // ── 登记草稿合同 ──────────────────────────────────────────────────────
        ids::CREATE_CONTRACT => {
            let title = args["title"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("title required".into()))?;
            let direction_str = args["direction"].as_str().unwrap_or("other");
            let direction = ContractDirection::parse(direction_str)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let counterparty_name = args["counterparty_name"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("counterparty_name required".into()))?;
            // amount 以字符串传入（避免浮点精度问题）
            let amount_str = args["amount"]
                .as_str()
                .unwrap_or("0");
            let amount = amount_str.parse::<rust_decimal::Decimal>()
                .map_err(|e| OfficeDispatchError::Validation(format!("amount: {e}")))?;
            let currency = args["currency"].as_str().unwrap_or("CNY").to_string();
            let contract_no = args["contract_no"].as_str().map(str::to_string);
            let counterparty_tax_no = args["counterparty_tax_no"].as_str().map(str::to_string);
            let effective_date = args["effective_date"]
                .as_str()
                .map(|s| {
                    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_err(|e| OfficeDispatchError::Validation(format!("effective_date: {e}")))
                })
                .transpose()?;
            let expiry_date = args["expiry_date"]
                .as_str()
                .map(|s| {
                    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_err(|e| OfficeDispatchError::Validation(format!("expiry_date: {e}")))
                })
                .transpose()?;
            let remark = args["remark"].as_str().map(str::to_string);
            let ctr = store
                .create_contract(NewContract {
                    contract_no,
                    title: title.to_string(),
                    direction,
                    counterparty_name: counterparty_name.to_string(),
                    counterparty_tax_no,
                    amount,
                    currency,
                    effective_date,
                    expiry_date,
                    remark,
                })
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(ctr)?)
        }

        // ── 合同状态流转 ──────────────────────────────────────────────────────
        ids::UPDATE_CONTRACT_STATUS => {
            let contract_id = args["contract_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("contract_id required".into()))?;
            let to_str = args["to"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("to required".into()))?;
            let to = ContractStatus::parse(to_str)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let ctr = store
                .transition_status(contract_id, to)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(ctr)?)
        }

        // ── 关联发票 / 订单到合同（幂等） ─────────────────────────────────────
        ids::LINK_CONTRACT => {
            let contract_id = args["contract_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("contract_id required".into()))?;
            let ref_kind_str = args["ref_kind"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("ref_kind required".into()))?;
            let ref_kind = ContractRefKind::parse(ref_kind_str)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let ref_id = args["ref_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("ref_id required".into()))?;
            let note = args["note"].as_str();
            let link = store
                .link_ref(contract_id, ref_kind, ref_id, note)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(link)?)
        }

        // ── 查询合同（单条 or 列表） ──────────────────────────────────────────
        ids::QUERY_CONTRACT => {
            if let Some(contract_id) = args["contract_id"].as_str() {
                // 按 id 读单条
                let ctr = store
                    .get_contract(contract_id)
                    .await
                    .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                Ok(serde_json::to_value(ctr)?)
            } else {
                // 按状态列表（status 可选）
                let status = args["status"]
                    .as_str()
                    .map(ContractStatus::parse)
                    .transpose()
                    .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                let limit = args["limit"].as_i64().unwrap_or(20);
                let list = store
                    .list_contracts(status, limit)
                    .await
                    .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                Ok(serde_json::to_value(list)?)
            }
        }

        _ => Err(office_suite_core::OfficeDispatchError::UnknownCapability(cap_id.to_string())),
    }
}
