use crate::network::{HttpMethod, HttpRequest, HttpResponse, NetworkAccess, NetworkError};
use async_trait::async_trait;

/// reqwest 实现的 NetworkAccess。redirect::none = SSRF 基线（保留 llm.rs 原行为）。
pub struct ReqwestNetwork;

impl ReqwestNetwork {
    pub fn new() -> Self {
        Self
    }
}

impl Default for ReqwestNetwork {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl NetworkAccess for ReqwestNetwork {
    async fn request(&self, req: HttpRequest) -> Result<HttpResponse, NetworkError> {
        // None = no overall timeout (long LLM agentic complete_chat). Some(d) = hard deadline.
        // reqwest default is no request timeout when `.timeout(...)` is omitted.
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none());
        if let Some(d) = req.timeout {
            builder = builder.timeout(d);
        }
        let client = builder
            .build()
            .map_err(|e| NetworkError::Transport(e.to_string()))?;
        let mut rb = match req.method {
            HttpMethod::Get => client.get(&req.url),
            HttpMethod::Post => client.post(&req.url),
        };
        for (k, v) in &req.headers {
            rb = rb.header(k.as_str(), v.as_str());
        }
        if let Some(body) = req.body {
            rb = rb.body(body);
        }
        let resp = rb.send().await.map_err(|e| {
            if e.is_timeout() {
                NetworkError::Timeout
            } else {
                NetworkError::Transport(e.to_string())
            }
        })?;
        let status = resp.status().as_u16();
        let body = resp
            .bytes()
            .await
            .map_err(|e| NetworkError::Transport(e.to_string()))?
            .to_vec();
        Ok(HttpResponse { status, body })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::{HttpMethod, HttpRequest, NetworkAccess};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn reqwest_network_posts_and_reads_body() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await.unwrap();
            let resp = "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\npong";
            sock.write_all(resp.as_bytes()).await.unwrap();
            sock.flush().await.unwrap();
        });

        let net = ReqwestNetwork::new();
        let resp = net.request(HttpRequest {
            method: HttpMethod::Post,
            url: format!("http://{addr}/v1/chat"),
            headers: vec![("content-type".into(), "application/json".into())],
            body: Some(b"{}".to_vec()),
            timeout: Some(Duration::from_secs(5)),
        }).await.unwrap();

        server.await.unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"pong");
    }
}
