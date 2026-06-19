//! fa-piao.com L1 适配层（复用 connector_host 范式·端点+凭据可配 env·占位待商务签约）。
//!
//! 根本模型（见税务方案 §0）：每个 AgentOS X 实例就是**那家公司自己的开票工具**——
//! 绑自己税号 + 自己跟 fa-piao.com 签约拿的 AppKey/AppSecret，开自己公司的票。
//! 没有跨租户、没有代开。凭据是部署方自己的（OS 安全凭据存储·本批次只持引用不持明文）。
//!
//! # 形态（税务方案 §4.6）
//! 薄 L1 适配层：底层走 fa-piao MCP/REST，外层包成我们的意图能力（不裸透传）。
//! 本批次提供 **config + transport trait + 占位实现**；真实 fa-piao MCP/REST 调用
//! 需商务签约拿到 endpoint/AppKey/AppSecret 后实现（[`FapiaoTransport`] 换真实 impl）。

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// fa-piao.com 适配器配置（端点 + 凭据引用可配·占位待商务签约）。
///
/// 凭据 = 部署方自己的（用户首配时填·走 OS 安全凭据存储 0600·此处只持**引用**不持明文，
/// 对齐鉴权铁律：不在代码/内存裸存 secret）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FapiaoConnectorConfig {
    /// fa-piao REST/MCP 基地址（env `FAPIAO_API_BASE`·占位默认官方域名）。
    pub api_base: String,
    /// 销方（开票方）税号（部署方自己的公司税号·首配填）。
    pub seller_tax_no: Option<String>,
    /// AppKey 凭据引用（如 `vault:fapiao-appkey`·非明文·首配填后存安全凭据）。
    pub app_key_ref: Option<String>,
    /// AppSecret 凭据引用（如 `vault:fapiao-appsecret`·非明文）。
    pub app_secret_ref: Option<String>,
    /// 是否走 fa-piao 自带 MCP Server（true）还是 REST（false）。默认 MCP（方案 §4.5 自带 MCP 最顺）。
    pub use_mcp: bool,
}

impl Default for FapiaoConnectorConfig {
    fn default() -> Self {
        Self {
            api_base: "https://api.fa-piao.com".to_string(),
            seller_tax_no: None,
            app_key_ref: None,
            app_secret_ref: None,
            use_mcp: true,
        }
    }
}

impl FapiaoConnectorConfig {
    /// 从环境变量装载（占位·真凭据由用户首配写安全存储后注入引用）。
    ///
    /// - `FAPIAO_API_BASE`：基地址（缺省官方域名）。
    /// - `FAPIAO_SELLER_TAX_NO`：销方税号。
    /// - `FAPIAO_APP_KEY_REF` / `FAPIAO_APP_SECRET_REF`：凭据引用（非明文）。
    /// - `FAPIAO_USE_MCP`：`false` 切 REST，否则默认 MCP。
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(base) = std::env::var("FAPIAO_API_BASE") {
            if !base.trim().is_empty() {
                cfg.api_base = base;
            }
        }
        cfg.seller_tax_no = std::env::var("FAPIAO_SELLER_TAX_NO").ok().filter(|s| !s.is_empty());
        cfg.app_key_ref = std::env::var("FAPIAO_APP_KEY_REF").ok().filter(|s| !s.is_empty());
        cfg.app_secret_ref = std::env::var("FAPIAO_APP_SECRET_REF").ok().filter(|s| !s.is_empty());
        if let Ok(v) = std::env::var("FAPIAO_USE_MCP") {
            cfg.use_mcp = v != "false" && v != "0";
        }
        cfg
    }

    /// 凭据是否已配齐（税号 + AppKey + AppSecret 都有引用 → 适配器可激活）。
    /// 凭据未配齐时三能力执行返 [`ConnectorError::NotConfigured`]（配了即激活·方案 §4.7）。
    pub fn is_configured(&self) -> bool {
        self.seller_tax_no.as_ref().is_some_and(|s| !s.trim().is_empty())
            && self.app_key_ref.as_ref().is_some_and(|s| !s.trim().is_empty())
            && self.app_secret_ref.as_ref().is_some_and(|s| !s.trim().is_empty())
    }
}

/// fa-piao 适配层错误。
#[derive(Debug, Error)]
pub enum ConnectorError {
    /// 凭据未配齐（用户尚未首配税号/AppKey/AppSecret·或未签约）。
    #[error("fa-piao connector not configured (seller_tax_no/app_key/app_secret missing)")]
    NotConfigured,
    /// fa-piao 端点通信失败（真实接入后用）。
    #[error("fa-piao upstream error: {0}")]
    Upstream(String),
    /// 占位实现：真实接入待商务签约。
    #[error("fa-piao transport not implemented (pending commercial signup): {0}")]
    NotImplemented(String),
}

/// fa-piao 开票请求（适配层入参·价税合计 / 明细等已在意图能力内组装）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FapiaoIssueRequest {
    /// 幂等流水号（意图能力生成·防重复开票·方案 §4 幂等流水号）。
    pub serial_no: String,
    pub buyer_name: String,
    pub buyer_tax_no: Option<String>,
    /// 价税合计（分·避免浮点；适配层落 fa-piao 时转元）。
    pub total_amount_cents: i64,
    pub remark: Option<String>,
}

/// fa-piao 开票回执（取号 / PDF·异步回调到位后回填）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FapiaoIssueReceipt {
    /// 数电票号码（20 位·取号成功后）。
    pub invoice_number: String,
    /// 发票 PDF 下载地址（异步回调返回）。
    pub pdf_url: Option<String>,
}

/// fa-piao 查验结果（收票真伪查验·方案 §4 invoice.receive）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FapiaoVerifyResult {
    /// 是否查验通过（真票）。
    pub valid: bool,
    /// 异常原因（已红冲/无效等·valid=false 时填）。
    pub anomaly: Option<String>,
}

/// fa-piao 适配传输 trait（底层 MCP/REST·本批次占位·真实接入待商务签约）。
///
/// 三个意图能力（issue/receive/credit_note）都经此 trait 调 fa-piao；
/// 测试 / 开发用 [`PlaceholderTransport`]，真接入换实现 fa-piao MCP Server/REST 的 impl。
#[async_trait]
pub trait FapiaoTransport: Send + Sync {
    /// 调 fa-piao 开票 API（取号·异步回 PDF）。
    async fn issue(&self, req: &FapiaoIssueRequest) -> Result<FapiaoIssueReceipt, ConnectorError>;

    /// 调 fa-piao 查验 API（收票真伪查验）。
    async fn verify(&self, invoice_number: &str) -> Result<FapiaoVerifyResult, ConnectorError>;

    /// 调 fa-piao 红字确认单 + 红票开具 API（红冲·强制人工已在能力层把关）。
    async fn issue_red(
        &self,
        original_invoice_number: &str,
        red_info_no: &str,
    ) -> Result<FapiaoIssueReceipt, ConnectorError>;
}

/// 占位传输实现（批次3 骨架·真接入待 fa-piao 商务签约）。
///
/// `configured=false` 时所有调用返 [`ConnectorError::NotConfigured`]（模拟未配凭据）；
/// `configured=true` 时返 [`ConnectorError::NotImplemented`]（凭据已配但真链路待签约接入），
/// 让上层能力的护栏 / 状态机 / 落库逻辑可被单测覆盖，而不假装真开出了票。
#[derive(Debug, Clone, Default)]
pub struct PlaceholderTransport {
    configured: bool,
}

impl PlaceholderTransport {
    /// 未配凭据的占位（所有调用 NotConfigured）。
    pub fn unconfigured() -> Self {
        Self { configured: false }
    }

    /// 已配凭据的占位（调用 NotImplemented·真链路待签约）。
    pub fn configured() -> Self {
        Self { configured: true }
    }
}

#[async_trait]
impl FapiaoTransport for PlaceholderTransport {
    async fn issue(&self, req: &FapiaoIssueRequest) -> Result<FapiaoIssueReceipt, ConnectorError> {
        if !self.configured {
            return Err(ConnectorError::NotConfigured);
        }
        Err(ConnectorError::NotImplemented(format!(
            "issue serial={}",
            req.serial_no
        )))
    }

    async fn verify(&self, invoice_number: &str) -> Result<FapiaoVerifyResult, ConnectorError> {
        if !self.configured {
            return Err(ConnectorError::NotConfigured);
        }
        Err(ConnectorError::NotImplemented(format!(
            "verify {invoice_number}"
        )))
    }

    async fn issue_red(
        &self,
        original_invoice_number: &str,
        red_info_no: &str,
    ) -> Result<FapiaoIssueReceipt, ConnectorError> {
        if !self.configured {
            return Err(ConnectorError::NotConfigured);
        }
        Err(ConnectorError::NotImplemented(format!(
            "issue_red original={original_invoice_number} red_info={red_info_no}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_unconfigured_until_credentials_set() {
        let cfg = FapiaoConnectorConfig::default();
        assert_eq!(cfg.api_base, "https://api.fa-piao.com");
        assert!(cfg.use_mcp, "default 走 fa-piao 自带 MCP");
        assert!(!cfg.is_configured(), "默认无凭据 = 未配置");
    }

    #[test]
    fn config_is_configured_only_with_all_three_credentials() {
        let mut cfg = FapiaoConnectorConfig::default();
        cfg.seller_tax_no = Some("91110000XX".into());
        assert!(!cfg.is_configured());
        cfg.app_key_ref = Some("vault:fapiao-appkey".into());
        assert!(!cfg.is_configured());
        cfg.app_secret_ref = Some("vault:fapiao-appsecret".into());
        assert!(cfg.is_configured(), "三凭据齐 = 已配置即激活");
    }

    #[tokio::test]
    async fn placeholder_unconfigured_returns_not_configured() {
        let t = PlaceholderTransport::unconfigured();
        let req = FapiaoIssueRequest {
            serial_no: "S-1".into(),
            buyer_name: "买方".into(),
            buyer_tax_no: None,
            total_amount_cents: 100,
            remark: None,
        };
        assert!(matches!(t.issue(&req).await, Err(ConnectorError::NotConfigured)));
        assert!(matches!(t.verify("123").await, Err(ConnectorError::NotConfigured)));
        assert!(matches!(
            t.issue_red("123", "R-1").await,
            Err(ConnectorError::NotConfigured)
        ));
    }

    #[tokio::test]
    async fn placeholder_configured_returns_not_implemented_pending_signup() {
        let t = PlaceholderTransport::configured();
        let req = FapiaoIssueRequest {
            serial_no: "S-1".into(),
            buyer_name: "买方".into(),
            buyer_tax_no: None,
            total_amount_cents: 100,
            remark: None,
        };
        assert!(matches!(
            t.issue(&req).await,
            Err(ConnectorError::NotImplemented(_))
        ));
    }
}
