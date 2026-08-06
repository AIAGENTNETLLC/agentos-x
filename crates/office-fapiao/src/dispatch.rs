//! office-fapiao dispatch：local 默认闭环；provider 需凭据。

use std::sync::Arc;

use rust_decimal::Decimal;
use serde::Deserialize;

use office_suite_core::{InstanceContext, OfficeDispatchError, OfficePgBackend};
use office_ledger::FapiaoStore;

use crate::{
    capability::{capability_ids, RiskGate},
    connector::{FapiaoConnectorConfig, PlaceholderTransport},
    service::{FapiaoService, FapiaoServiceError, InvoiceSource, IssueIntent, ReceiveIntent},
};

#[derive(Debug, Deserialize)]
struct IssueArgs {
    serial_no: String,
    buyer_name: String,
    #[serde(default)]
    buyer_tax_no: Option<String>,
    total_amount: String,
    #[serde(default)]
    is_new_buyer: bool,
    #[serde(default)]
    is_special_item: bool,
    #[serde(default)]
    remark: Option<String>,
    #[serde(default)]
    human_approved: bool,
    /// local（默认）| provider
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    seller_name: Option<String>,
    #[serde(default)]
    seller_tax_no: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ReceiveArgs {
    invoice_number: String,
    #[serde(default = "yes")]
    amount_matches_order: bool,
    #[serde(default)]
    human_approved: bool,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    buyer_name: Option<String>,
    #[serde(default)]
    seller_name: Option<String>,
    #[serde(default)]
    total_amount: Option<String>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct CreditNoteArgs {
    original_invoice_number: String,
    red_info_no: String,
    #[serde(default)]
    human_approved: bool,
    #[serde(default)]
    source: Option<String>,
}

pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    match cap_id {
        capability_ids::INVOICE_ISSUE => invoice_issue(args, ctx, backend).await,
        capability_ids::INVOICE_RECEIVE => invoice_receive(args, ctx, backend).await,
        capability_ids::INVOICE_CREDIT_NOTE => invoice_credit_note(args, ctx, backend).await,
        _ => Err(OfficeDispatchError::UnknownCapability(cap_id.to_string())),
    }
}

fn build_service(
    source: InvoiceSource,
    backend: &OfficePgBackend,
    ctx: &InstanceContext,
) -> Result<FapiaoService, OfficeDispatchError> {
    let pool = backend.pool().clone();
    let store = FapiaoStore::new(pool, ctx);
    let transport: Arc<dyn crate::connector::FapiaoTransport> = match source {
        InvoiceSource::Local => Arc::new(PlaceholderTransport::unconfigured()),
        InvoiceSource::Provider => {
            let cfg = FapiaoConnectorConfig::from_env();
            if !cfg.is_configured() {
                return Err(OfficeDispatchError::Validation(
                    "fa-piao 凭据未配（FAPIAO_SELLER_TAX_NO / AX_BILLING_KEY / AX_BILLING_TOKEN）\
                     ，或改用 source=local 本地票闭环"
                        .into(),
                ));
            }
            Arc::new(PlaceholderTransport::configured())
        }
    };
    Ok(FapiaoService::new(RiskGate::default(), transport, store))
}

fn map_err(e: FapiaoServiceError) -> OfficeDispatchError {
    match e {
        FapiaoServiceError::HumanApprovalRequired(decision) => {
            OfficeDispatchError::RequiresHumanApproval(
                serde_json::to_value(&decision).unwrap_or(serde_json::json!({
                    "decision": "requires_human_approval"
                })),
            )
        }
        FapiaoServiceError::Connector(e) => {
            OfficeDispatchError::Engine(format!("fa-piao 适配层：{e}"))
        }
        FapiaoServiceError::Ledger(e) => OfficeDispatchError::Store(format!("票据库：{e}")),
    }
}

async fn invoice_issue(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: IssueArgs = serde_json::from_value(args)?;
    let source = InvoiceSource::parse(a.source.as_deref().unwrap_or("local"));
    let total = a.total_amount.trim().parse::<Decimal>().map_err(|e| {
        OfficeDispatchError::Validation(format!("total_amount 解析失败：{e}"))
    })?;
    let svc = build_service(source, backend, ctx)?;
    let intent = IssueIntent {
        serial_no: a.serial_no,
        buyer_name: a.buyer_name,
        buyer_tax_no: a.buyer_tax_no,
        total_amount: total,
        is_new_buyer: a.is_new_buyer,
        is_special_item: a.is_special_item,
        remark: a.remark,
        source,
        seller_name: a
            .seller_name
            .unwrap_or_else(|| "AgentOS Local Seller".into()),
        seller_tax_no: a.seller_tax_no,
    };
    svc.issue(&intent, a.human_approved)
        .await
        .map_err(map_err)
}

async fn invoice_receive(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: ReceiveArgs = serde_json::from_value(args)?;
    let source = InvoiceSource::parse(a.source.as_deref().unwrap_or("local"));
    let total = a
        .total_amount
        .as_deref()
        .unwrap_or("0")
        .parse::<Decimal>()
        .unwrap_or(Decimal::ZERO);
    let svc = build_service(source, backend, ctx)?;
    let intent = ReceiveIntent {
        invoice_number: a.invoice_number,
        amount_matches_order: a.amount_matches_order,
        source,
        buyer_name: a.buyer_name.unwrap_or_else(|| "Buyer".into()),
        seller_name: a.seller_name.unwrap_or_else(|| "Seller".into()),
        total_amount: total,
    };
    svc.receive(&intent, a.human_approved)
        .await
        .map_err(map_err)
}

async fn invoice_credit_note(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: CreditNoteArgs = serde_json::from_value(args)?;
    let source = InvoiceSource::parse(a.source.as_deref().unwrap_or("local"));
    if source == InvoiceSource::Provider && !a.human_approved {
        return Err(OfficeDispatchError::RequiresHumanApproval(serde_json::json!({
            "decision": "requires_human_approval",
            "reasons": ["红冲极高风险·强制人工审批"],
            "risk": "critical",
        })));
    }
    let svc = build_service(source, backend, ctx)?;
    svc.credit_note(
        &a.original_invoice_number,
        &a.red_info_no,
        a.human_approved,
        source,
    )
    .await
    .map_err(map_err)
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
        let err = dispatch("office.fapiao.bogus", json!({}), &make_ctx(), &make_backend())
            .await
            .unwrap_err();
        assert!(matches!(err, OfficeDispatchError::UnknownCapability(_)));
    }

    #[tokio::test]
    async fn provider_without_creds_validation() {
        std::env::remove_var("AX_BILLING_ID");
        std::env::remove_var("AX_BILLING_KEY");
        std::env::remove_var("AX_BILLING_TOKEN");
        std::env::remove_var("FAPIAO_SELLER_TAX_NO");
        let err = dispatch(
            capability_ids::INVOICE_ISSUE,
            json!({
                "serial_no": "S-1",
                "buyer_name": "买方",
                "total_amount": "1000",
                "source": "provider",
            }),
            &make_ctx(),
            &make_backend(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, OfficeDispatchError::Validation(_)));
    }
}
