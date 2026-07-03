//! office-fapiao dispatch 函数（A-5/6/7·invoice.issue / receive / credit_note）。
//!
//! transport 在此处从 env 构造真实 L1 适配器（`FapiaoConnectorConfig::from_env()`）。
//! 凭据未配齐（`is_configured() == false`）时降级为 `PlaceholderTransport::unconfigured()`，
//! 三能力均返 `OfficeDispatchError::Validation`（提示用户配置凭据），而非假装接上。
//!
//! # env 键（fa-piao 凭据·见 connector.rs）
//! - `AX_BILLING_URL`：基地址（缺省 `https://api.fa-piao.com`）
//! - `FAPIAO_SELLER_TAX_NO`：销方税号（首配填）
//! - `AX_BILLING_KEY` / `AX_BILLING_TOKEN`：凭据引用（非明文·首配填后存安全凭据）
//! - `FAPIAO_USE_MCP`：`false` 切 REST，否则默认 MCP
//!
//! 凭据未配→ 三能力返 Validation，不返 NotImplemented。
//! 凭据已配→ 到 PlaceholderTransport::configured()（等待商务签约后换真实 HTTP impl）→ Engine("not implemented")。

use std::sync::Arc;

use rust_decimal::Decimal;
use serde::Deserialize;

use office_suite_core::{InstanceContext, OfficePgBackend, OfficeDispatchError};
// PgPool は OfficePgBackend::pool() 经由 office_suite_core 传递，dispatch.rs 不直接依赖 sqlx。
use office_ledger::FapiaoStore;

use crate::{
    capability::{capability_ids, RiskGate},
    connector::{FapiaoConnectorConfig, PlaceholderTransport},
    service::{FapiaoService, FapiaoServiceError, IssueIntent, ReceiveIntent},
};

// ── 入参 struct（从 args JSON 反序列化） ──────────────────────────────

/// invoice.issue 入参。
#[derive(Debug, Deserialize)]
struct IssueArgs {
    /// 幂等流水号（agent 生成·防重开）。
    serial_no: String,
    buyer_name: String,
    #[serde(default)]
    buyer_tax_no: Option<String>,
    /// 价税合计（元·字符串以免浮点丢精·用 Decimal 解析）。
    total_amount: String,
    #[serde(default)]
    is_new_buyer: bool,
    #[serde(default)]
    is_special_item: bool,
    #[serde(default)]
    remark: Option<String>,
    /// 超阈值 / 新购方时：operator 已确认人工审批（首次不传→ RequiresHumanApproval）。
    #[serde(default)]
    human_approved: bool,
}

/// invoice.receive 入参。
#[derive(Debug, Deserialize)]
struct ReceiveArgs {
    invoice_number: String,
    /// 金额是否与采购单一致（agent 业务层先匹配）。
    #[serde(default = "yes")]
    amount_matches_order: bool,
    #[serde(default)]
    human_approved: bool,
}

fn yes() -> bool {
    true
}

/// invoice.credit_note 入参。
#[derive(Debug, Deserialize)]
struct CreditNoteArgs {
    original_invoice_number: String,
    red_info_no: String,
    /// 红冲恒需人工：首次不传→ RequiresHumanApproval；operator 确认后传 true 才真执行。
    #[serde(default)]
    human_approved: bool,
}

// ── 主 dispatch 函数 ─────────────────────────────────────────────────

/// office-fapiao 统一 dispatch 入口。
///
/// 根据 `cap_id` 路由到三能力；transport 从 env 按需构造。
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

// ── transport 构造辅助 ────────────────────────────────────────────────

/// 从 env 构造 FapiaoService。
///
/// 凭据齐 → `PlaceholderTransport::configured()`（等商务签约后替换真 HTTP impl）。
/// 凭据缺 → `PlaceholderTransport::unconfigured()`（调用时返 ConnectorError::NotConfigured）。
/// pool 经 `backend.pool().clone()` 传入，dispatch.rs 不直接依赖 sqlx。
fn build_service(
    cfg: &FapiaoConnectorConfig,
    backend: &OfficePgBackend,
    ctx: &InstanceContext,
) -> FapiaoService {
    let pool = backend.pool().clone();
    let transport: Arc<dyn crate::connector::FapiaoTransport> = if cfg.is_configured() {
        // 凭据已配：占位 configured（真链路待商务签约·占位返 NotImplemented）。
        Arc::new(PlaceholderTransport::configured())
    } else {
        // 凭据未配：占位 unconfigured（明确返 NotConfigured·提示首配）。
        Arc::new(PlaceholderTransport::unconfigured())
    };
    let store = FapiaoStore::new(pool, ctx);
    FapiaoService::new(RiskGate::default(), transport, store)
}

// ── 三能力实现 ────────────────────────────────────────────────────────

/// invoice.issue：开蓝票（A-5）。
async fn invoice_issue(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: IssueArgs = serde_json::from_value(args)?;
    // 检查 fa-piao 凭据是否已配（env）。
    let cfg = FapiaoConnectorConfig::from_env();
    if !cfg.is_configured() {
        return Err(OfficeDispatchError::Validation(
            "fa-piao 凭据未配（FAPIAO_SELLER_TAX_NO / AX_BILLING_KEY / AX_BILLING_TOKEN）\
             ，请在首配界面填写商务签约后的凭据".to_string(),
        ));
    }
    let total = a.total_amount.trim().parse::<Decimal>().map_err(|e| {
        OfficeDispatchError::Validation(format!("total_amount 解析失败：{e}"))
    })?;
    let svc = build_service(&cfg, backend, ctx);
    let intent = IssueIntent {
        serial_no: a.serial_no,
        buyer_name: a.buyer_name,
        buyer_tax_no: a.buyer_tax_no,
        total_amount: total,
        is_new_buyer: a.is_new_buyer,
        is_special_item: a.is_special_item,
        remark: a.remark,
    };
    match svc.issue(&intent, a.human_approved).await {
        Ok(receipt) => serde_json::to_value(&receipt)
            .map_err(|e| OfficeDispatchError::Engine(format!("序列化开票回执失败：{e}"))),
        Err(FapiaoServiceError::HumanApprovalRequired(decision)) => {
            Err(OfficeDispatchError::RequiresHumanApproval(
                serde_json::to_value(&decision).unwrap_or(serde_json::json!({"decision": "requires_human_approval"})),
            ))
        }
        Err(FapiaoServiceError::Connector(e)) => {
            Err(OfficeDispatchError::Engine(format!("fa-piao 适配层：{e}")))
        }
        Err(FapiaoServiceError::Ledger(e)) => {
            Err(OfficeDispatchError::Store(format!("票据库：{e}")))
        }
    }
}

/// invoice.receive：收票入账（A-6）。
async fn invoice_receive(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: ReceiveArgs = serde_json::from_value(args)?;
    let cfg = FapiaoConnectorConfig::from_env();
    if !cfg.is_configured() {
        return Err(OfficeDispatchError::Validation(
            "fa-piao 凭据未配（FAPIAO_SELLER_TAX_NO / AX_BILLING_KEY / AX_BILLING_TOKEN）\
             ，请在首配界面填写商务签约后的凭据".to_string(),
        ));
    }
    let svc = build_service(&cfg, backend, ctx);
    let intent = ReceiveIntent {
        invoice_number: a.invoice_number,
        amount_matches_order: a.amount_matches_order,
    };
    match svc.receive(&intent, a.human_approved).await {
        Ok(decision) => serde_json::to_value(&decision)
            .map_err(|e| OfficeDispatchError::Engine(format!("序列化收票结果失败：{e}"))),
        Err(FapiaoServiceError::HumanApprovalRequired(decision)) => {
            Err(OfficeDispatchError::RequiresHumanApproval(
                serde_json::to_value(&decision).unwrap_or(serde_json::json!({"decision": "requires_human_approval"})),
            ))
        }
        Err(FapiaoServiceError::Connector(e)) => {
            Err(OfficeDispatchError::Engine(format!("fa-piao 适配层：{e}")))
        }
        Err(FapiaoServiceError::Ledger(e)) => {
            Err(OfficeDispatchError::Store(format!("票据库：{e}")))
        }
    }
}

/// invoice.credit_note：红冲（A-7·强制人工·`human_approved=true` 才真执行）。
async fn invoice_credit_note(
    args: serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let a: CreditNoteArgs = serde_json::from_value(args)?;
    let cfg = FapiaoConnectorConfig::from_env();
    if !cfg.is_configured() {
        // 红冲：凭据未配也先过人工门（护栏在适配层之前·`service::credit_note` 会先拦）。
        // 但为了给调用方清晰提示，凭据未配时若也未审批，直接返 RequiresHumanApproval（含凭据提示）。
        if !a.human_approved {
            return Err(OfficeDispatchError::RequiresHumanApproval(serde_json::json!({
                "decision": "requires_human_approval",
                "reasons": ["红冲极高风险·强制人工审批（影响进项税转出·不可撤销）",
                             "另：fa-piao 凭据未配，需先完成首配"],
                "risk": "critical",
            })));
        }
        return Err(OfficeDispatchError::Validation(
            "fa-piao 凭据未配（FAPIAO_SELLER_TAX_NO / AX_BILLING_KEY / AX_BILLING_TOKEN）\
             ，请在首配界面填写商务签约后的凭据".to_string(),
        ));
    }
    let svc = build_service(&cfg, backend, ctx);
    match svc
        .credit_note(&a.original_invoice_number, &a.red_info_no, a.human_approved)
        .await
    {
        Ok(receipt) => serde_json::to_value(&receipt)
            .map_err(|e| OfficeDispatchError::Engine(format!("序列化红冲回执失败：{e}"))),
        Err(FapiaoServiceError::HumanApprovalRequired(decision)) => {
            Err(OfficeDispatchError::RequiresHumanApproval(
                serde_json::to_value(&decision).unwrap_or(serde_json::json!({"decision": "requires_human_approval"})),
            ))
        }
        Err(FapiaoServiceError::Connector(e)) => {
            Err(OfficeDispatchError::Engine(format!("fa-piao 适配层（真链路待商务签约）：{e}")))
        }
        Err(FapiaoServiceError::Ledger(e)) => {
            Err(OfficeDispatchError::Store(format!("票据库：{e}")))
        }
    }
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

    // 串行化所有修改 AX_BILLING_* 环境变量的测试，避免并发覆盖。
    static BILLING_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[tokio::test]
    async fn unknown_capability_returns_error() {
        let ctx = make_ctx();
        let backend = make_backend();
        let err = dispatch("office.fapiao.bogus", json!({}), &ctx, &backend)
            .await
            .unwrap_err();
        assert!(matches!(err, OfficeDispatchError::UnknownCapability(_)));
    }

    #[tokio::test]
    async fn issue_without_configured_credentials_returns_validation() {
        let _guard = BILLING_ENV_LOCK.lock().unwrap();
        // env 未设 FAPIAO_SELLER_TAX_NO 等 → Validation 提示首配。
        std::env::remove_var("AX_BILLING_ID");
        std::env::remove_var("AX_BILLING_KEY");
        std::env::remove_var("AX_BILLING_TOKEN");
        let ctx = make_ctx();
        let backend = make_backend();
        let err = dispatch(
            capability_ids::INVOICE_ISSUE,
            json!({
                "serial_no": "S-1",
                "buyer_name": "买方",
                "total_amount": "1000",
            }),
            &ctx,
            &backend,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, OfficeDispatchError::Validation(_)));
    }

    #[tokio::test]
    async fn credit_note_without_approval_and_no_creds_returns_requires_human() {
        let _guard = BILLING_ENV_LOCK.lock().unwrap();
        std::env::remove_var("AX_BILLING_ID");
        std::env::remove_var("AX_BILLING_KEY");
        std::env::remove_var("AX_BILLING_TOKEN");
        let ctx = make_ctx();
        let backend = make_backend();
        let err = dispatch(
            capability_ids::INVOICE_CREDIT_NOTE,
            json!({ "original_invoice_number": "inv-001", "red_info_no": "R-1" }),
            &ctx,
            &backend,
        )
        .await
        .unwrap_err();
        // 护栏：人工门比凭据检查更早触发。
        assert!(matches!(err, OfficeDispatchError::RequiresHumanApproval(_)));
    }

    #[tokio::test]
    async fn issue_bad_total_amount_returns_validation() {
        let _guard = BILLING_ENV_LOCK.lock().unwrap();
        // 设置假凭据让配置通过，但 total_amount 不是数字。
        std::env::set_var("AX_BILLING_ID", "91110000XX");
        std::env::set_var("AX_BILLING_KEY", "vault:key");
        std::env::set_var("AX_BILLING_TOKEN", "vault:secret");
        let ctx = make_ctx();
        let backend = make_backend();
        let err = dispatch(
            capability_ids::INVOICE_ISSUE,
            json!({ "serial_no": "S-1", "buyer_name": "买方", "total_amount": "not-a-number" }),
            &ctx,
            &backend,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, OfficeDispatchError::Validation(_)));
        // 清理 env，避免影响其他测试。
        std::env::remove_var("AX_BILLING_ID");
        std::env::remove_var("AX_BILLING_KEY");
        std::env::remove_var("AX_BILLING_TOKEN");
    }
}
