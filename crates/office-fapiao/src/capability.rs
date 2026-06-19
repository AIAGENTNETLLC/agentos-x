//! 财税三能力（结果级意图能力·非 CRUD 透传·带护栏）。
//!
//! 对应税务方案 §4 三大 agent 能力（A-5/6/7）：
//! - [`InvoiceIssue`]（invoice.issue·开蓝票）：超阈值 / 新购方 → 人工确认门。
//! - [`InvoiceReceive`]（invoice.receive·收票）：查验 → 入账 → 勾选认证·异常不自动。
//! - [`InvoiceCreditNote`]（invoice.credit_note·红冲）：红字确认单·**强制人工审批**（极高风险·接 T0 风险门思路）。
//!
//! 护栏理念：能力先做**风险评估**（[`RiskGate`]），命中门 → 返回 [`GateDecision::RequiresHumanApproval`]，
//! agent 不自动执行，等 operator/人确认后再放行。红冲恒命中（强制人工），不受阈值影响。

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// 风险级别（对齐税务方案 §4 风险级列）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    /// 低（查验 / 查额度）。
    Low,
    /// 中（收票入账·异常需人工）。
    Medium,
    /// 高（开蓝票·超阈值/新购方需人工）。
    High,
    /// 极高（红冲·强制人工·不可撤销·影响进项税转出）。
    Critical,
}

/// 风险门决策。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum GateDecision {
    /// 放行（低风险 / 未命中任何门）·agent 可自动执行。
    AutoAllowed,
    /// 命中人工确认门·需 operator/人确认后才放行（agent 不自动执行）。
    RequiresHumanApproval {
        /// 命中原因（中文·UI 展示给确认人）。
        reasons: Vec<String>,
        /// 风险级别。
        risk: RiskLevel,
    },
}

impl GateDecision {
    /// 是否需要人工审批。
    pub fn requires_human(&self) -> bool {
        matches!(self, Self::RequiresHumanApproval { .. })
    }

    /// 是否可 agent 自动执行。
    pub fn is_auto_allowed(&self) -> bool {
        matches!(self, Self::AutoAllowed)
    }
}

/// 开票风险门配置（阈值可配·默认按方案 §4 建议 >1 万人工确认）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RiskGate {
    /// 开票金额（价税合计）超此阈值 → 人工确认。默认 10000 元（方案建议）。
    pub issue_amount_threshold: Decimal,
}

impl Default for RiskGate {
    fn default() -> Self {
        Self {
            // 1 万元（价税合计·CNY）。
            issue_amount_threshold: Decimal::new(10000, 0),
        }
    }
}

impl RiskGate {
    /// 用显式阈值构造。
    pub fn with_threshold(threshold: Decimal) -> Self {
        Self {
            issue_amount_threshold: threshold,
        }
    }

    /// 评估开蓝票风险门（A-5）。
    ///
    /// 命中人工确认条件（方案 §4·任一即触发）：
    /// - 价税合计 > 阈值（默认 1 万）；
    /// - 首次给新购方开票（`is_new_buyer`）；
    /// - 特殊票种（不动产 / 机动车·`is_special_item`）。
    /// 都不命中 → AutoAllowed。开蓝票基础风险级 High。
    pub fn evaluate_issue(
        &self,
        total_amount: Decimal,
        is_new_buyer: bool,
        is_special_item: bool,
    ) -> GateDecision {
        let mut reasons = Vec::new();
        if total_amount > self.issue_amount_threshold {
            reasons.push(format!(
                "金额超阈值（价税合计 {total_amount} > {}）",
                self.issue_amount_threshold
            ));
        }
        if is_new_buyer {
            reasons.push("首次给新购方开票".to_string());
        }
        if is_special_item {
            reasons.push("特殊票种（不动产/机动车）".to_string());
        }
        if reasons.is_empty() {
            GateDecision::AutoAllowed
        } else {
            GateDecision::RequiresHumanApproval {
                reasons,
                risk: RiskLevel::High,
            }
        }
    }

    /// 评估收票入账风险门（A-6·中风险）。
    ///
    /// 异常票（已红冲 / 无效 / 查验不过）或金额与采购单不符 → 人工，**不自动入账**（方案 §4）。
    /// 正常 + 金额匹配 → AutoAllowed。
    pub fn evaluate_receive(&self, verify_valid: bool, amount_matches_order: bool) -> GateDecision {
        let mut reasons = Vec::new();
        if !verify_valid {
            reasons.push("异常票（查验不通过 / 已红冲 / 无效）".to_string());
        }
        if !amount_matches_order {
            reasons.push("金额与采购单不符".to_string());
        }
        if reasons.is_empty() {
            GateDecision::AutoAllowed
        } else {
            GateDecision::RequiresHumanApproval {
                reasons,
                risk: RiskLevel::Medium,
            }
        }
    }

    /// 评估红冲风险门（A-7·极高风险·**强制人工**·无条件）。
    ///
    /// 红冲影响进项税转出、不可撤销 → 恒返 RequiresHumanApproval（不受任何阈值/参数影响）。
    /// agent 只准备红字确认单 + 提交，绝不自动执行（方案 §4 / D3）。
    pub fn evaluate_credit_note(&self) -> GateDecision {
        GateDecision::RequiresHumanApproval {
            reasons: vec!["红冲极高风险·强制人工审批（影响进项税转出·不可撤销）".to_string()],
            risk: RiskLevel::Critical,
        }
    }
}

/// 财税三能力 id（注册进办公能力目录·agent 自知）。
pub mod capability_ids {
    /// 开蓝票。
    pub const INVOICE_ISSUE: &str = "office.fapiao.invoice.issue";
    /// 收票入账。
    pub const INVOICE_RECEIVE: &str = "office.fapiao.invoice.receive";
    /// 红冲。
    pub const INVOICE_CREDIT_NOTE: &str = "office.fapiao.invoice.credit_note";
}

/// 把三能力注册进办公能力目录（让 agent 开机即自知“我能开票/收票/红冲”）。
///
/// 复用 office-suite-core 的 [`office_suite_core::OfficeCapabilityRegistry`]·
/// 红冲标 `approval_required`（强制人工）。
pub fn register_fapiao_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    registry.register(
        OfficeCapability::new(
            capability_ids::INVOICE_ISSUE,
            OfficeCapabilityCategory::Fapiao,
            "开具数电蓝票（超阈值/新购方/特殊票种需人工确认）",
        )
        .with_approval_required(),
    )?;
    registry.register(OfficeCapability::new(
        capability_ids::INVOICE_RECEIVE,
        OfficeCapabilityCategory::Fapiao,
        "收票入账：查验→匹配→勾选认证（异常票/金额不符不自动入账）",
    ))?;
    registry.register(
        OfficeCapability::new(
            capability_ids::INVOICE_CREDIT_NOTE,
            OfficeCapabilityCategory::Fapiao,
            "红冲（红字确认单·强制人工审批·极高风险不可撤销）",
        )
        .with_approval_required(),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_under_threshold_known_buyer_auto_allowed() {
        let gate = RiskGate::default();
        let d = gate.evaluate_issue(Decimal::new(5000, 0), false, false);
        assert!(d.is_auto_allowed());
    }

    #[test]
    fn issue_over_threshold_requires_human() {
        let gate = RiskGate::default();
        let d = gate.evaluate_issue(Decimal::new(20000, 0), false, false);
        assert!(d.requires_human());
        match d {
            GateDecision::RequiresHumanApproval { reasons, risk } => {
                assert_eq!(risk, RiskLevel::High);
                assert!(reasons.iter().any(|r| r.contains("超阈值")));
            }
            _ => panic!("expected human approval"),
        }
    }

    #[test]
    fn issue_new_buyer_requires_human_even_under_threshold() {
        let gate = RiskGate::default();
        let d = gate.evaluate_issue(Decimal::new(100, 0), true, false);
        assert!(d.requires_human());
    }

    #[test]
    fn issue_special_item_requires_human() {
        let gate = RiskGate::default();
        let d = gate.evaluate_issue(Decimal::new(100, 0), false, true);
        assert!(d.requires_human());
    }

    #[test]
    fn issue_custom_threshold() {
        let gate = RiskGate::with_threshold(Decimal::new(500, 0));
        assert!(gate.evaluate_issue(Decimal::new(600, 0), false, false).requires_human());
        assert!(gate.evaluate_issue(Decimal::new(400, 0), false, false).is_auto_allowed());
    }

    #[test]
    fn receive_normal_matched_auto_allowed() {
        let gate = RiskGate::default();
        assert!(gate.evaluate_receive(true, true).is_auto_allowed());
    }

    #[test]
    fn receive_invalid_or_mismatch_requires_human() {
        let gate = RiskGate::default();
        assert!(gate.evaluate_receive(false, true).requires_human());
        assert!(gate.evaluate_receive(true, false).requires_human());
        match gate.evaluate_receive(false, false) {
            GateDecision::RequiresHumanApproval { reasons, risk } => {
                assert_eq!(risk, RiskLevel::Medium);
                assert_eq!(reasons.len(), 2);
            }
            _ => panic!("expected human approval"),
        }
    }

    #[test]
    fn credit_note_always_requires_human_critical() {
        let gate = RiskGate::default();
        let d = gate.evaluate_credit_note();
        assert!(d.requires_human(), "红冲必须强制人工·无条件");
        match d {
            GateDecision::RequiresHumanApproval { risk, .. } => {
                assert_eq!(risk, RiskLevel::Critical);
            }
            _ => panic!("红冲不可能自动放行"),
        }
    }

    #[test]
    fn register_capabilities_into_office_registry() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_fapiao_capabilities(&mut reg).unwrap();
        assert_eq!(reg.len(), 3);
        // 开票 + 红冲标强制审批；收票不标。
        assert!(reg.get(capability_ids::INVOICE_ISSUE).unwrap().approval_required);
        assert!(reg.get(capability_ids::INVOICE_CREDIT_NOTE).unwrap().approval_required);
        assert!(!reg.get(capability_ids::INVOICE_RECEIVE).unwrap().approval_required);
    }
}
