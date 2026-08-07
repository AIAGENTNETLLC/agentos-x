use async_trait::async_trait;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
}

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// `None` = 不设请求总超时（agentic LLM complete_chat 等长调用）。
    /// `Some(d)` = reqwest client/request 总超时。
    pub timeout: Option<Duration>,
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum NetworkError {
    #[error("network transport error: {0}")]
    Transport(String),
    #[error("request timed out")]
    Timeout,
    #[error("blocked by SSRF guard: {0}")]
    Blocked(String),
}

/// 机制层出站网络窄口。soul 只依赖此 trait，不依赖任何 HTTP client crate（技术栈防火墙）。
#[async_trait]
pub trait NetworkAccess: Send + Sync {
    async fn request(&self, req: HttpRequest) -> Result<HttpResponse, NetworkError>;
}

/// SSRF guard for web.fetch：解析 URL，仅放行 https + 无 userinfo + 所有解析出的 IP
/// 都不在私网/loopback/link-local/reserved 范围（防 agent 被诱导打内网/云 metadata 端点）。
/// 返回解析后的 Url（用它发请求，避免再次字符串拼接歧义）。
/// 返回 (已验证 Url, host, 已验证的 SocketAddr 列表)。调用方必须用这批 addr 钉死连接
/// （reqwest resolve_to_addrs），**不可再让 reqwest 重新解析 host**——否则 validate 与 fetch
/// 之间 DNS 可被 rebind 到内网（TOCTOU）。
pub fn validate_public_fetch_url(
    raw: &str,
) -> Result<(reqwest::Url, String, Vec<std::net::SocketAddr>), String> {
    use std::net::ToSocketAddrs;
    let url = reqwest::Url::parse(raw).map_err(|e| format!("invalid url: {e}"))?;
    if url.scheme() != "https" {
        return Err("only https URLs are allowed for web.fetch".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("URLs with embedded credentials (userinfo) are not allowed".to_string());
    }
    let host = url
        .host_str()
        .ok_or_else(|| "url has no host".to_string())?
        .to_string();
    let port = url.port_or_known_default().unwrap_or(443);
    // host 字面量本身就是 IP 的情况也会被 to_socket_addrs 覆盖。
    let addrs: Vec<std::net::SocketAddr> = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| format!("host resolution failed: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err("host did not resolve to any address".to_string());
    }
    // 任一解析 IP 落私网/保留范围即拒（DNS 可返多条）。
    for addr in &addrs {
        if ip_is_disallowed(&addr.ip()) {
            return Err(
                "url resolves to a private/reserved address; refused (SSRF guard)".to_string(),
            );
        }
    }
    Ok((url, host, addrs))
}

/// 私网/loopback/link-local/reserved IP 判定（SSRF 拒绝集）。
/// 覆盖 IPv4 127/8、10/8、172.16/12、192.168/16、169.254/16(含云 metadata 169.254.169.254)、
/// 0/8、broadcast、documentation；IPv6 ::1、未指定、fc00::/7(ULA)、fe80::/10(link-local)，
/// 并把 IPv4-mapped/compatible/6to4/Teredo IPv6 还原成内嵌 IPv4 复查（防 `::ffff:127.0.0.1` 绕过）。
pub fn ip_is_disallowed(ip: &std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.octets()[0] == 0
        }
        std::net::IpAddr::V6(v6) => {
            // 先把内嵌 IPv4 的 IPv6 形态还原成 IPv4 复查（核心绕过点）。
            if let Some(v4) = v6.to_ipv4_mapped() {
                return ip_is_disallowed(&std::net::IpAddr::V4(v4));
            }
            if let Some(v4) = v6.to_ipv4() {
                // ::a.b.c.d（含 ::ffff: 已被上面捕获）；::1/::0 由下方 loopback/unspecified 兜底。
                return ip_is_disallowed(&std::net::IpAddr::V4(v4));
            }
            let seg = v6.segments();
            // 6to4 (2002::/16)：内嵌 v4 在 segments[1..3]。
            if seg[0] == 0x2002 {
                let v4 = std::net::Ipv4Addr::new(
                    (seg[1] >> 8) as u8,
                    (seg[1] & 0xff) as u8,
                    (seg[2] >> 8) as u8,
                    (seg[2] & 0xff) as u8,
                );
                return ip_is_disallowed(&std::net::IpAddr::V4(v4));
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || (seg[0] & 0xfe00) == 0xfc00      // fc00::/7 ULA
                || (seg[0] & 0xffc0) == 0xfe80      // fe80::/10 link-local
                || seg[0] == 0x2001 && seg[1] == 0x0000  // Teredo 2001::/32
                || (seg[0] & 0xff00) == 0x0100      // 100::/8 discard-only
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    struct StubNet(u16, &'static str);
    #[async_trait::async_trait]
    impl NetworkAccess for StubNet {
        async fn request(&self, _req: HttpRequest) -> Result<HttpResponse, NetworkError> {
            Ok(HttpResponse { status: self.0, body: self.1.as_bytes().to_vec() })
        }
    }

    #[tokio::test]
    async fn network_access_dispatches_via_trait_object() {
        let net: Arc<dyn NetworkAccess> = Arc::new(StubNet(200, "ok"));
        let resp = net.request(HttpRequest {
            method: HttpMethod::Post,
            url: "https://x.test".into(),
            headers: vec![("content-type".into(), "application/json".into())],
            body: Some(b"{}".to_vec()),
            timeout: Some(Duration::from_secs(5)),
        }).await.unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"ok");
    }

    use std::net::IpAddr;

    #[test]
    fn ssrf_rejects_private_and_metadata_ips() {
        for ip in [
            "127.0.0.1", "10.0.0.1", "172.16.0.1", "192.168.1.1",
            "169.254.169.254", "0.0.0.0",
        ] {
            assert!(ip_is_disallowed(&ip.parse::<IpAddr>().unwrap()), "{ip} should be blocked");
        }
    }

    #[test]
    fn ssrf_rejects_ipv4_mapped_ipv6_loopback() {
        // ::ffff:127.0.0.1 绕过点必须被还原复查拦下
        assert!(ip_is_disallowed(&"::ffff:127.0.0.1".parse::<IpAddr>().unwrap()));
        assert!(ip_is_disallowed(&"::1".parse::<IpAddr>().unwrap()));
    }

    #[test]
    fn ssrf_allows_public_ips() {
        for ip in ["8.8.8.8", "1.1.1.1", "2606:4700:4700::1111"] {
            assert!(!ip_is_disallowed(&ip.parse::<IpAddr>().unwrap()), "{ip} should be allowed");
        }
    }

    #[test]
    fn ssrf_rejects_non_https_and_userinfo() {
        assert!(validate_public_fetch_url("http://example.com").is_err());
        assert!(validate_public_fetch_url("https://user:pass@example.com").is_err());
    }
}
