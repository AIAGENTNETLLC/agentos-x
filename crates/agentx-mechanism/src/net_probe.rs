//! NetworkProbe trait + ReqwestNetworkProbe 实现。
//! 精简结果类型，不引入 serde/schema，供 product 层映射成 DTO。

use async_trait::async_trait;
use std::time::Duration;

/// 单次探测精简结果（无 JsonSchema/ToSchema，不携带 DTO 语义）。
#[derive(Debug, Clone)]
pub struct ProbeOutcome {
    pub reachable: bool,
    pub status_code: Option<u16>,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
    pub dns_resolved: bool,
    pub tls_ok: Option<bool>,
}

/// 网络探测 trait：async probe + 阻塞 probe_blocking 两面。
#[async_trait]
pub trait NetworkProbe: Send + Sync {
    async fn probe(&self, url: &str, timeout_ms: u64, expected_status: u16) -> ProbeOutcome;
    fn probe_blocking(&self, url: &str, timeout_ms: u64, expected_status: u16) -> ProbeOutcome;
}

/// reqwest 实现的 NetworkProbe。
pub struct ReqwestNetworkProbe {
    async_client: reqwest::Client,
    blocking_client: Option<reqwest::blocking::Client>,
}

impl ReqwestNetworkProbe {
    pub fn new() -> Self {
        let async_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(5))
            .no_proxy()
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let blocking_client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(5))
            .no_proxy()
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new());

        Self {
            async_client,
            blocking_client: Some(blocking_client),
        }
    }
}

impl Default for ReqwestNetworkProbe {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl NetworkProbe for ReqwestNetworkProbe {
    async fn probe(&self, url: &str, timeout_ms: u64, expected_status: u16) -> ProbeOutcome {
        let start = std::time::Instant::now();

        let result = self
            .async_client
            .get(url)
            .timeout(Duration::from_millis(timeout_ms))
            .send()
            .await;

        let latency = start.elapsed().as_millis() as u64;

        match result {
            Ok(response) => {
                let status_code = response.status().as_u16();
                let reachable = status_code == expected_status
                    || (expected_status == 200 && response.status().is_success());
                ProbeOutcome {
                    reachable,
                    status_code: Some(status_code),
                    latency_ms: Some(latency),
                    error: if reachable {
                        None
                    } else {
                        Some(format!("unexpected status: {}", status_code))
                    },
                    dns_resolved: true,
                    tls_ok: Some(url.starts_with("https://")),
                }
            }
            Err(e) => {
                let is_dns_error = e.is_connect()
                    || e.to_string().contains("dns")
                    || e.to_string().contains("resolve");
                let is_tls_error = e.to_string().contains("tls")
                    || e.to_string().contains("certificate")
                    || e.to_string().contains("ssl");
                ProbeOutcome {
                    reachable: false,
                    status_code: None,
                    latency_ms: Some(latency),
                    error: Some(e.to_string()),
                    dns_resolved: !is_dns_error,
                    tls_ok: if is_tls_error { Some(false) } else { None },
                }
            }
        }
    }

    fn probe_blocking(&self, url: &str, timeout_ms: u64, expected_status: u16) -> ProbeOutcome {
        let start = std::time::Instant::now();

        let result = match self.blocking_client.as_ref() {
            Some(c) => c
                .get(url)
                .timeout(Duration::from_millis(timeout_ms))
                .send(),
            None => {
                return ProbeOutcome {
                    reachable: false,
                    status_code: None,
                    latency_ms: None,
                    error: Some("no blocking client available".to_string()),
                    dns_resolved: false,
                    tls_ok: None,
                };
            }
        };

        let latency = start.elapsed().as_millis() as u64;

        match result {
            Ok(response) => {
                let status_code = response.status().as_u16();
                let reachable = status_code == expected_status
                    || (expected_status == 200 && response.status().is_success());
                ProbeOutcome {
                    reachable,
                    status_code: Some(status_code),
                    latency_ms: Some(latency),
                    error: if reachable {
                        None
                    } else {
                        Some(format!("unexpected status: {}", status_code))
                    },
                    dns_resolved: true,
                    tls_ok: Some(url.starts_with("https://")),
                }
            }
            Err(e) => {
                let is_dns_error = e.is_connect()
                    || e.to_string().contains("dns")
                    || e.to_string().contains("resolve");
                let is_tls_error = e.to_string().contains("tls")
                    || e.to_string().contains("certificate")
                    || e.to_string().contains("ssl");
                ProbeOutcome {
                    reachable: false,
                    status_code: None,
                    latency_ms: Some(latency),
                    error: Some(e.to_string()),
                    dns_resolved: !is_dns_error,
                    tls_ok: if is_tls_error { Some(false) } else { None },
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ReqwestNetworkProbe::new() 不应 panic。
    #[test]
    fn new_does_not_panic() {
        let _probe = ReqwestNetworkProbe::new();
    }

    /// Default 构造等价于 new()，不 panic。
    #[test]
    fn default_does_not_panic() {
        let _probe = ReqwestNetworkProbe::default();
    }

    /// 连接不可达端口，probe_blocking 应返回 reachable=false 且 error 有值。
    #[test]
    fn probe_blocking_unreachable_returns_false() {
        let probe = ReqwestNetworkProbe::new();
        // port 9 (discard) 在本机通常不监听，连接会立即被拒绝。
        let outcome = probe.probe_blocking("http://127.0.0.1:9", 2000, 200);
        assert!(!outcome.reachable, "应不可达");
        assert!(outcome.error.is_some(), "应有 error 字符串");
    }

    /// probe_blocking 对不同端口（port 1）也返回 reachable=false。
    #[test]
    fn probe_blocking_port1_also_unreachable() {
        let probe = ReqwestNetworkProbe::new();
        // port 1 (tcpmux) 在本机通常也不监听。
        let outcome = probe.probe_blocking("http://127.0.0.1:1", 2000, 200);
        assert!(!outcome.reachable, "port 1 应不可达");
        assert!(outcome.error.is_some(), "应有 error 字符串");
    }
}
