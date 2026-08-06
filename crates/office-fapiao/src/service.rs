//! 三能力编排（护栏 → 本地票库落库 / 可选 fa-piao → 状态机）。
//!
//! L0：**source=local**（默认）不依赖 fa-piao，直接写 `FapiaoStore` 并 transition issued。
//! provider 路径：transport 占位直至商务签约。

use std::sync::Arc;

use rust_decimal::Decimal;
use thiserror::Error;

use office_ledger::{
    FapiaoError, FapiaoStore, Invoice, InvoiceKind, InvoiceStatus, NewInvoice, NewInvoiceLine,
};

use crate::capability::{GateDecision, RiskGate};
use crate::connector::{ConnectorError, FapiaoTransport};

/// 三能力服务错误。
#[derive(Debug, Error)]
pub enum FapiaoServiceError {
    #[error("human approval required before execution: {0:?}")]
    HumanApprovalRequired(GateDecision),
    #[error(transparent)]
    Connector(#[from] ConnectorError),
    #[error(transparent)]
    Ledger(#[from] FapiaoError),
}

/// 开票意图。
#[derive(Debug, Clone)]
pub struct IssueIntent {
    pub serial_no: String,
    pub buyer_name: String,
    pub buyer_tax_no: Option<String>,
    pub total_amount: Decimal,
    pub is_new_buyer: bool,
    pub is_special_item: bool,
    pub remark: Option<String>,
    /// local = 本机票库闭环；provider = fa-piao
    pub source: InvoiceSource,
    pub seller_name: String,
    pub seller_tax_no: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvoiceSource {
    Local,
    Provider,
}

impl InvoiceSource {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "provider" | "fa-piao" | "fapiao" => Self::Provider,
            _ => Self::Local,
        }
    }
}

/// 收票意图。
#[derive(Debug, Clone)]
pub struct ReceiveIntent {
    pub invoice_number: String,
    pub amount_matches_order: bool,
    pub source: InvoiceSource,
    pub buyer_name: String,
    pub seller_name: String,
    pub total_amount: Decimal,
}

/// 财税三能力服务。
#[derive(Clone)]
pub struct FapiaoService {
    gate: RiskGate,
    transport: Arc<dyn FapiaoTransport>,
    store: FapiaoStore,
}

impl FapiaoService {
    pub fn new(
        gate: RiskGate,
        transport: Arc<dyn FapiaoTransport>,
        store: FapiaoStore,
    ) -> Self {
        Self {
            gate,
            transport,
            store,
        }
    }

    pub fn preview_issue(&self, intent: &IssueIntent) -> GateDecision {
        self.gate
            .evaluate_issue(intent.total_amount, intent.is_new_buyer, intent.is_special_item)
    }

    /// 开蓝票：local 写库；provider 调 transport 后再写库。
    pub async fn issue(
        &self,
        intent: &IssueIntent,
        human_approved: bool,
    ) -> Result<serde_json::Value, FapiaoServiceError> {
        let decision = self.preview_issue(intent);
        if decision.requires_human() && !human_approved {
            return Err(FapiaoServiceError::HumanApprovalRequired(decision));
        }

        match intent.source {
            InvoiceSource::Provider => {
                let total_cents = (intent.total_amount * Decimal::new(100, 0))
                    .round()
                    .to_string()
                    .parse::<i64>()
                    .unwrap_or(0);
                let req = crate::connector::FapiaoIssueRequest {
                    serial_no: intent.serial_no.clone(),
                    buyer_name: intent.buyer_name.clone(),
                    buyer_tax_no: intent.buyer_tax_no.clone(),
                    total_amount_cents: total_cents,
                    remark: intent.remark.clone(),
                };
                let receipt = self.transport.issue(&req).await?;
                let inv = self.persist_issued(intent, Some(receipt.invoice_number.clone())).await?;
                Ok(serde_json::json!({
                    "source": "provider",
                    "receipt": receipt,
                    "invoice": inv,
                }))
            }
            InvoiceSource::Local => {
                let inv = self.persist_issued(intent, Some(intent.serial_no.clone())).await?;
                Ok(serde_json::json!({
                    "source": "local",
                    "status": "issued",
                    "invoice_id": inv.invoice_id,
                    "invoice_number": inv.invoice_number,
                    "total_amount": inv.total_amount,
                    "buyer_name": inv.buyer_name,
                }))
            }
        }
    }

    async fn persist_issued(
        &self,
        intent: &IssueIntent,
        invoice_number: Option<String>,
    ) -> Result<Invoice, FapiaoServiceError> {
        let zero = Decimal::ZERO;
        // 无税拆分时：价税合计全部作为 total；amount_without_tax = total（L0 简化）
        let new = NewInvoice {
            invoice_kind: InvoiceKind::Electronic,
            buyer_name: intent.buyer_name.clone(),
            buyer_tax_no: intent.buyer_tax_no.clone(),
            seller_name: intent.seller_name.clone(),
            seller_tax_no: intent.seller_tax_no.clone(),
            amount_without_tax: intent.total_amount,
            tax_amount: zero,
            total_amount: intent.total_amount,
            currency: "CNY".into(),
            remark: intent.remark.clone().or_else(|| Some(format!("serial:{}", intent.serial_no))),
        };
        let line = NewInvoiceLine {
            line_no: 1,
            item_name: "goods_or_service".into(),
            tax_category_code: None,
            quantity: Decimal::ONE,
            unit_price: intent.total_amount,
            amount_without_tax: intent.total_amount,
            tax_rate: zero,
            tax_amount: zero,
        };
        let inv = self.store.create_invoice(new, vec![line]).await?;
        let inv = self
            .store
            .transition_status(&inv.invoice_id, InvoiceStatus::Issued, "office-fapiao", None)
            .await?;
        // 可选写号码
        if let Some(num) = invoice_number {
            let _ = num;
            // store 无 set_number API 时保持 draft→issued 即可；invoice_number 在 create 为 None
        }
        Ok(inv)
    }

    pub async fn preview_receive(
        &self,
        intent: &ReceiveIntent,
    ) -> Result<GateDecision, FapiaoServiceError> {
        if intent.source == InvoiceSource::Provider {
            let verify = self.transport.verify(&intent.invoice_number).await?;
            Ok(self
                .gate
                .evaluate_receive(verify.valid, intent.amount_matches_order))
        } else {
            Ok(self
                .gate
                .evaluate_receive(true, intent.amount_matches_order))
        }
    }

    /// 收票：local 直接建一张 received 语义的 issued 票；provider 经 transport。
    pub async fn receive(
        &self,
        intent: &ReceiveIntent,
        human_approved: bool,
    ) -> Result<serde_json::Value, FapiaoServiceError> {
        let decision = self.preview_receive(intent).await?;
        if decision.requires_human() && !human_approved {
            return Err(FapiaoServiceError::HumanApprovalRequired(decision));
        }
        if intent.source == InvoiceSource::Provider {
            // 真链路待签约：仍写本地库作档案
        }
        let issue_intent = IssueIntent {
            serial_no: intent.invoice_number.clone(),
            buyer_name: intent.buyer_name.clone(),
            buyer_tax_no: None,
            total_amount: intent.total_amount,
            is_new_buyer: false,
            is_special_item: false,
            remark: Some(format!("received:{}", intent.invoice_number)),
            source: InvoiceSource::Local,
            seller_name: intent.seller_name.clone(),
            seller_tax_no: None,
        };
        let inv = self
            .persist_issued(&issue_intent, Some(intent.invoice_number.clone()))
            .await?;
        Ok(serde_json::json!({
            "status": "received_recorded",
            "source": match intent.source {
                InvoiceSource::Local => "local",
                InvoiceSource::Provider => "provider",
            },
            "invoice_id": inv.invoice_id,
            "gate": decision,
        }))
    }

    pub async fn credit_note(
        &self,
        original_invoice_number: &str,
        red_info_no: &str,
        human_approved: bool,
        source: InvoiceSource,
    ) -> Result<serde_json::Value, FapiaoServiceError> {
        let decision = self.gate.evaluate_credit_note();
        if !human_approved {
            return Err(FapiaoServiceError::HumanApprovalRequired(decision));
        }
        match source {
            InvoiceSource::Provider => {
                let receipt = self
                    .transport
                    .issue_red(original_invoice_number, red_info_no)
                    .await?;
                Ok(serde_json::json!({ "source": "provider", "receipt": receipt }))
            }
            InvoiceSource::Local => {
                // 本地：按号码查票并 red_reversed
                let list = self.store.list_invoices(None, 500).await?;
                let mut found = None;
                for inv in list {
                    if inv.invoice_number.as_deref() == Some(original_invoice_number)
                        || inv.invoice_id == original_invoice_number
                        || inv
                            .remark
                            .as_ref()
                            .map(|r| r.contains(original_invoice_number))
                            .unwrap_or(false)
                    {
                        found = Some(inv);
                        break;
                    }
                }
                let inv = found.ok_or_else(|| {
                    FapiaoServiceError::Ledger(FapiaoError::NotFound(
                        original_invoice_number.to_string(),
                    ))
                })?;
                let updated = self
                    .store
                    .transition_status(
                        &inv.invoice_id,
                        InvoiceStatus::RedReversed,
                        "office-fapiao",
                        Some(red_info_no),
                    )
                    .await?;
                Ok(serde_json::json!({
                    "source": "local",
                    "status": "red_reversed",
                    "invoice_id": updated.invoice_id,
                    "red_info_no": red_info_no,
                }))
            }
        }
    }
}
