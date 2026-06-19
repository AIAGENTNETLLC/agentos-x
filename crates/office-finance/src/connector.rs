//! 国内云财务 API L1 适配占位（畅捷通 / 金蝶 / 用友·待商务签约）。
//!
//! 税务方案 §6：国内会计准则开源软件稀缺 → 走 L1 适配对接国内云财务 API +
//! agent 财务技能（凭证 / 对账 / 报表）。**公司自己的 agent 做公司自己的账**（自己装自己用），
//! 不涉代理记账。本批次提供 config + transport trait + 占位实现；真接入待签约。

use async_trait::async_trait;
use thiserror::Error;

use crate::voucher::Voucher;

/// 国内云财务服务商（可配·占位）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinanceProvider {
    /// 畅捷通（用友旗下小微）。
    Chanjet,
    /// 金蝶。
    Kingdee,
    /// 用友。
    Yonyou,
    /// 仅本地（不接外部云财务·只用内置凭证 / 报表）。
    LocalOnly,
}

impl FinanceProvider {
    /// 稳定字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Chanjet => "chanjet",
            Self::Kingdee => "kingdee",
            Self::Yonyou => "yonyou",
            Self::LocalOnly => "local_only",
        }
    }

    /// 从字符串解析（缺省 / 未知 → LocalOnly）。
    pub fn parse(s: &str) -> Self {
        match s {
            "chanjet" => Self::Chanjet,
            "kingdee" => Self::Kingdee,
            "yonyou" => Self::Yonyou,
            _ => Self::LocalOnly,
        }
    }
}

/// 财务 L1 适配配置（端点 + 凭据引用可配·占位待签约）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinanceConnectorConfig {
    pub provider: FinanceProvider,
    /// API 基地址（env `FINANCE_API_BASE`）。
    pub api_base: Option<String>,
    /// 凭据引用（非明文·env `FINANCE_CREDENTIAL_REF`）。
    pub credential_ref: Option<String>,
}

impl Default for FinanceConnectorConfig {
    fn default() -> Self {
        Self {
            provider: FinanceProvider::LocalOnly,
            api_base: None,
            credential_ref: None,
        }
    }
}

impl FinanceConnectorConfig {
    /// 从环境变量装载（占位）。
    pub fn from_env() -> Self {
        Self {
            provider: std::env::var("FINANCE_PROVIDER")
                .map(|s| FinanceProvider::parse(&s))
                .unwrap_or(FinanceProvider::LocalOnly),
            api_base: std::env::var("FINANCE_API_BASE").ok().filter(|s| !s.is_empty()),
            credential_ref: std::env::var("FINANCE_CREDENTIAL_REF").ok().filter(|s| !s.is_empty()),
        }
    }

    /// 是否接外部云财务（非 LocalOnly 且凭据已配）。
    pub fn is_external_configured(&self) -> bool {
        self.provider != FinanceProvider::LocalOnly
            && self.credential_ref.as_ref().is_some_and(|s| !s.trim().is_empty())
    }
}

/// 财务适配错误。
#[derive(Debug, Error)]
pub enum FinanceConnectorError {
    /// 外部云财务未配凭据（LocalOnly 或缺凭据）。
    #[error("external finance provider not configured")]
    NotConfigured,
    /// 真接入待商务签约。
    #[error("finance transport not implemented (pending commercial signup): {0}")]
    NotImplemented(String),
    /// 上游错误。
    #[error("finance upstream error: {0}")]
    Upstream(String),
}

/// 财务适配传输 trait（把凭证推到外部云财务·本批次占位）。
#[async_trait]
pub trait FinanceTransport: Send + Sync {
    /// 把一张凭证推送到外部云财务（过账）。
    async fn push_voucher(&self, voucher: &Voucher) -> Result<String, FinanceConnectorError>;
}

/// 占位传输（真接入待签约）。
#[derive(Debug, Clone, Default)]
pub struct PlaceholderFinanceTransport {
    external_configured: bool,
}

impl PlaceholderFinanceTransport {
    /// 未配外部云财务（push 返 NotConfigured）。
    pub fn local_only() -> Self {
        Self {
            external_configured: false,
        }
    }

    /// 已配（push 返 NotImplemented·真链路待签约）。
    pub fn external_configured() -> Self {
        Self {
            external_configured: true,
        }
    }
}

#[async_trait]
impl FinanceTransport for PlaceholderFinanceTransport {
    async fn push_voucher(&self, voucher: &Voucher) -> Result<String, FinanceConnectorError> {
        if !self.external_configured {
            return Err(FinanceConnectorError::NotConfigured);
        }
        Err(FinanceConnectorError::NotImplemented(format!(
            "push_voucher {}",
            voucher.voucher_id
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voucher::{Direction, Voucher, VoucherEntry};
    use chrono::NaiveDate;
    use rust_decimal::Decimal;

    #[test]
    fn provider_roundtrip_and_default_local() {
        assert_eq!(FinanceProvider::parse("kingdee"), FinanceProvider::Kingdee);
        assert_eq!(FinanceProvider::parse("unknown"), FinanceProvider::LocalOnly);
        let cfg = FinanceConnectorConfig::default();
        assert_eq!(cfg.provider, FinanceProvider::LocalOnly);
        assert!(!cfg.is_external_configured());
    }

    #[test]
    fn external_configured_needs_provider_and_credential() {
        let mut cfg = FinanceConnectorConfig::default();
        cfg.provider = FinanceProvider::Chanjet;
        assert!(!cfg.is_external_configured(), "缺凭据不算配齐");
        cfg.credential_ref = Some("vault:chanjet".into());
        assert!(cfg.is_external_configured());
    }

    #[tokio::test]
    async fn placeholder_local_only_returns_not_configured() {
        let t = PlaceholderFinanceTransport::local_only();
        let v = Voucher::create(
            "org",
            None,
            NaiveDate::from_ymd_opt(2026, 6, 15).unwrap(),
            vec![
                VoucherEntry { account_code: "1002".into(), direction: Direction::Debit, amount: Decimal::new(100, 0), summary: "t".into() },
                VoucherEntry { account_code: "6001".into(), direction: Direction::Credit, amount: Decimal::new(100, 0), summary: "t".into() },
            ],
            None,
        )
        .unwrap();
        assert!(matches!(
            t.push_voucher(&v).await,
            Err(FinanceConnectorError::NotConfigured)
        ));
    }
}
