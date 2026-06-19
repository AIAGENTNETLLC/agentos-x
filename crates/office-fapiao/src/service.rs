//! 三能力编排（护栏 → 落库 → 调 fa-piao → 状态机·绑 office-ledger）。
//!
//! 把 [`RiskGate`] 风险门 + [`FapiaoTransport`] L1 适配 + [`office_ledger::FapiaoStore`] 票据库
//! 串成结果级意图能力。命中人工门时返回 [`GateDecision::RequiresHumanApproval`]，
//! **不调 fa-piao、不开票**；操作放行（带 `human_approved=true`）后才真正执行。

use std::sync::Arc;

use rust_decimal::Decimal;
use thiserror::Error;

use office_ledger::FapiaoError;

use crate::capability::{GateDecision, RiskGate};
use crate::connector::{ConnectorError, FapiaoTransport};

/// 三能力服务错误。
#[derive(Debug, Error)]
pub enum FapiaoServiceError {
    /// 命中人工确认门·未带审批就执行（agent 不得绕门）。
    #[error("human approval required before execution: {0:?}")]
    HumanApprovalRequired(GateDecision),
    /// fa-piao 适配层错误。
    #[error(transparent)]
    Connector(#[from] ConnectorError),
    /// 票据库错误。
    #[error(transparent)]
    Ledger(#[from] FapiaoError),
}

/// 开票意图（agent 表达“给谁开多少的什么票”·能力层组装）。
#[derive(Debug, Clone)]
pub struct IssueIntent {
    /// 幂等流水号（防重复开票）。
    pub serial_no: String,
    pub buyer_name: String,
    pub buyer_tax_no: Option<String>,
    /// 价税合计。
    pub total_amount: Decimal,
    /// 是否首次给该购方开票（命中新购方门）。
    pub is_new_buyer: bool,
    /// 是否特殊票种（不动产/机动车·命中特殊票种门）。
    pub is_special_item: bool,
    pub remark: Option<String>,
}

/// 收票意图。
#[derive(Debug, Clone)]
pub struct ReceiveIntent {
    /// 待收票号码。
    pub invoice_number: String,
    /// 金额是否与采购单匹配（能力层先匹配业务单）。
    pub amount_matches_order: bool,
}

/// 财税三能力服务。持有风险门 + L1 适配 transport + 票据库 store。
#[derive(Clone)]
pub struct FapiaoService {
    gate: RiskGate,
    transport: Arc<dyn FapiaoTransport>,
    store: office_ledger::FapiaoStore,
}

impl FapiaoService {
    /// 构造服务（注入风险门 + transport + 票据库 store）。
    pub fn new(
        gate: RiskGate,
        transport: Arc<dyn FapiaoTransport>,
        store: office_ledger::FapiaoStore,
    ) -> Self {
        Self {
            gate,
            transport,
            store,
        }
    }

    /// 仅做开票风险评估（不执行·UI/agent 规划时先看是否要人工确认）。
    pub fn preview_issue(&self, intent: &IssueIntent) -> GateDecision {
        self.gate
            .evaluate_issue(intent.total_amount, intent.is_new_buyer, intent.is_special_item)
    }

    /// 开蓝票（A-5）。`human_approved` = operator/人是否已确认。
    ///
    /// 命中人工门且 `!human_approved` → 返 [`FapiaoServiceError::HumanApprovalRequired`]，不开票。
    /// 放行后调 fa-piao（占位待签约 → ConnectorError）。真链路接入后此处取号回执 + 回填票据库。
    pub async fn issue(
        &self,
        intent: &IssueIntent,
        human_approved: bool,
    ) -> Result<crate::connector::FapiaoIssueReceipt, FapiaoServiceError> {
        let decision = self.preview_issue(intent);
        if decision.requires_human() && !human_approved {
            return Err(FapiaoServiceError::HumanApprovalRequired(decision));
        }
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
        Ok(receipt)
    }

    /// 仅做收票风险评估（先查验·再评门）。
    pub async fn preview_receive(
        &self,
        intent: &ReceiveIntent,
    ) -> Result<GateDecision, FapiaoServiceError> {
        let verify = self.transport.verify(&intent.invoice_number).await?;
        Ok(self
            .gate
            .evaluate_receive(verify.valid, intent.amount_matches_order))
    }

    /// 收票入账（A-6）。查验 → 评门 → 异常/不符不自动入账（需人工）。
    /// `human_approved` = 异常票/金额不符场景由人确认是否仍入账。
    pub async fn receive(
        &self,
        intent: &ReceiveIntent,
        human_approved: bool,
    ) -> Result<GateDecision, FapiaoServiceError> {
        let decision = self.preview_receive(intent).await?;
        if decision.requires_human() && !human_approved {
            return Err(FapiaoServiceError::HumanApprovalRequired(decision));
        }
        // 放行：入账 + 勾选认证（真链路待签约·此处返回放行决策）。
        Ok(decision)
    }

    /// 红冲（A-7·**强制人工**·无条件）。
    ///
    /// 红冲恒命中人工门：`!human_approved` → HumanApprovalRequired（agent 绝不自动执行）。
    /// 即便传 `human_approved=true`（人已审批）才调 fa-piao 红字确认单 + 红票开具（占位待签约）。
    pub async fn credit_note(
        &self,
        original_invoice_number: &str,
        red_info_no: &str,
        human_approved: bool,
    ) -> Result<crate::connector::FapiaoIssueReceipt, FapiaoServiceError> {
        let decision = self.gate.evaluate_credit_note();
        if !human_approved {
            // 红冲恒需人工·绝不因任何条件自动放行。
            return Err(FapiaoServiceError::HumanApprovalRequired(decision));
        }
        let receipt = self
            .transport
            .issue_red(original_invoice_number, red_info_no)
            .await?;
        Ok(receipt)
    }

    /// 取底层票据库 store（落账 / 查询用）。
    pub fn store(&self) -> &office_ledger::FapiaoStore {
        &self.store
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connector::PlaceholderTransport;

    fn svc(transport: Arc<dyn FapiaoTransport>) -> FapiaoService {
        // store 需要 PgPool；单测用 lazy 池（不连接·只测护栏分支不触库）。
        // 这里用一个不会被触达的占位 store：护栏命中时根本不调 store / transport。
        // 为构造 FapiaoService 需要 store，用 sqlx lazy pool（connect_lazy 不立即连接）。
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
            .expect("lazy pool");
        let store = office_ledger::FapiaoStore::with_organization(pool, "org-test");
        FapiaoService::new(RiskGate::default(), transport, store)
    }

    #[tokio::test]
    async fn issue_over_threshold_blocks_without_approval() {
        let s = svc(Arc::new(PlaceholderTransport::configured()));
        let intent = IssueIntent {
            serial_no: "S-1".into(),
            buyer_name: "买方".into(),
            buyer_tax_no: None,
            total_amount: Decimal::new(50000, 0),
            is_new_buyer: false,
            is_special_item: false,
            remark: None,
        };
        // 超阈值未审批 → 挡住（不调 transport）
        let err = s.issue(&intent, false).await.unwrap_err();
        assert!(matches!(err, FapiaoServiceError::HumanApprovalRequired(_)));
    }

    #[tokio::test]
    async fn issue_under_threshold_passes_gate_then_hits_transport_placeholder() {
        let s = svc(Arc::new(PlaceholderTransport::configured()));
        let intent = IssueIntent {
            serial_no: "S-2".into(),
            buyer_name: "老客户".into(),
            buyer_tax_no: None,
            total_amount: Decimal::new(500, 0),
            is_new_buyer: false,
            is_special_item: false,
            remark: None,
        };
        // 过门 → 调 transport（占位 configured 返 NotImplemented·证明门已放行到适配层）
        let err = s.issue(&intent, false).await.unwrap_err();
        assert!(matches!(
            err,
            FapiaoServiceError::Connector(ConnectorError::NotImplemented(_))
        ));
    }

    #[tokio::test]
    async fn issue_over_threshold_with_approval_passes_to_transport() {
        let s = svc(Arc::new(PlaceholderTransport::configured()));
        let intent = IssueIntent {
            serial_no: "S-3".into(),
            buyer_name: "买方".into(),
            buyer_tax_no: None,
            total_amount: Decimal::new(50000, 0),
            is_new_buyer: true,
            is_special_item: false,
            remark: None,
        };
        // 已审批 → 过门 → 到适配层
        let err = s.issue(&intent, true).await.unwrap_err();
        assert!(matches!(
            err,
            FapiaoServiceError::Connector(ConnectorError::NotImplemented(_))
        ));
    }

    #[tokio::test]
    async fn credit_note_always_blocks_without_approval() {
        let s = svc(Arc::new(PlaceholderTransport::configured()));
        // 红冲无论如何·未审批 → 挡住
        let err = s.credit_note("inv-123", "R-1", false).await.unwrap_err();
        assert!(matches!(err, FapiaoServiceError::HumanApprovalRequired(_)));
    }

    #[tokio::test]
    async fn credit_note_with_approval_reaches_transport() {
        let s = svc(Arc::new(PlaceholderTransport::configured()));
        // 人已审批 → 才到适配层（占位 NotImplemented）
        let err = s.credit_note("inv-123", "R-1", true).await.unwrap_err();
        assert!(matches!(
            err,
            FapiaoServiceError::Connector(ConnectorError::NotImplemented(_))
        ));
    }

    #[tokio::test]
    async fn credit_note_unconfigured_still_blocks_on_approval_first() {
        let s = svc(Arc::new(PlaceholderTransport::unconfigured()));
        // 未配凭据但也未审批 → 先被人工门挡（护栏在适配层之前）
        let err = s.credit_note("inv-123", "R-1", false).await.unwrap_err();
        assert!(matches!(err, FapiaoServiceError::HumanApprovalRequired(_)));
    }
}
