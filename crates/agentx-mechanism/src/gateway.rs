//! T3 入站网关（机制层）：唯一持有 socket + TLS 终止的模块。
//!
//! 设计原则：
//! - 机制/策略分离：本模块只管 socket binding、TLS 握手、HTTP 路由分发；
//!   业务逻辑全部通过 `GatewayHandler` trait 交给上层（interaction/soul）。
//! - TLS 路径：rustls + tokio-rustls，cert/key 从 PEM 文件加载；
//!   无 TLS 时直接 plain TCP（bind 后 axum serve）。
//! - 路由：`GatewayConfig::routes` 声明允许的 method+path，命中则转发给 handler；
//!   未匹配返回 404。

use async_trait::async_trait;
use std::{net::SocketAddr, path::PathBuf, sync::Arc};

// ──────────────────────────────────────────
//  公开类型
// ──────────────────────────────────────────

/// 单条路由规格（mechanism 层只做 allow-list 路由；strategy 由 handler 决定）。
#[derive(Debug, Clone)]
pub struct RouteSpec {
    pub method: String,
    pub path: String,
}

/// TLS 终止配置（可选；为 None 时 plain HTTP）。
#[derive(Debug, Clone)]
pub struct TlsConfig {
    pub cert_pem_path: PathBuf,
    pub key_pem_path: PathBuf,
}

/// 入站网关配置。
#[derive(Debug, Clone)]
pub struct GatewayConfig {
    pub bind_addr: SocketAddr,
    pub tls: Option<TlsConfig>,
    pub routes: Vec<RouteSpec>,
}

/// 路由命中后交给上层处理的 trait。
/// 返回 `(status_code, body_bytes)`。
#[async_trait]
pub trait GatewayHandler: Send + Sync {
    async fn handle(&self, method: &str, path: &str, body: Vec<u8>) -> (u16, Vec<u8>);
}

// ──────────────────────────────────────────
//  内部路由状态（axum State）
// ──────────────────────────────────────────

#[derive(Clone)]
struct GatewayState {
    routes: Arc<Vec<RouteSpec>>,
    handler: Arc<dyn GatewayHandler>,
}

// ──────────────────────────────────────────
//  axum 路由处理
// ──────────────────────────────────────────

use axum::{
    body::Bytes,
    extract::{Request, State},
    http::StatusCode,
    response::IntoResponse,
    routing::any,
    Router,
};

async fn dispatch(
    State(state): State<GatewayState>,
    req: Request,
) -> impl IntoResponse {
    let method_str = req.method().as_str().to_uppercase();
    let path_str = req.uri().path().to_owned();

    // 路由匹配（按 allow-list 顺序首次匹配）
    let matched = state.routes.iter().any(|r| {
        r.method.to_uppercase() == method_str && r.path == path_str
    });

    if !matched {
        return (StatusCode::NOT_FOUND, Bytes::from_static(b"not found")).into_response();
    }

    // 读 body（有长度限制：16 MiB；防巨包攻击）
    let body_bytes: Vec<u8> = match axum::body::to_bytes(req.into_body(), 16 * 1024 * 1024).await {
        Ok(b) => b.to_vec(),
        Err(_) => {
            return (StatusCode::PAYLOAD_TOO_LARGE, Bytes::from_static(b"body too large"))
                .into_response()
        }
    };

    let (status, resp_body) = state.handler.handle(&method_str, &path_str, body_bytes).await;
    let status_code = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status_code, Bytes::from(resp_body)).into_response()
}

/// 根据 GatewayState 构建 axum Router（plain + TLS 公用同一套路由树）。
fn build_router(state: GatewayState) -> Router {
    // axum 0.7: "/" 匹配根，"/*wildcard" 匹配其余所有路径
    Router::new()
        .route("/", any(dispatch))
        .route("/*wildcard", any(dispatch))
        .with_state(state)
}

// ──────────────────────────────────────────
//  InboundGateway
// ──────────────────────────────────────────

pub struct InboundGateway;

impl InboundGateway {
    /// 启动入站网关，阻塞直到 serve 完成（通常永不完成，除非 listener 报错）。
    ///
    /// - `config.tls == None`：plain HTTP。
    /// - `config.tls == Some(_)`：rustls TLS 终止（cert/key 从 PEM 文件加载）。
    pub async fn serve(
        config: GatewayConfig,
        handler: Arc<dyn GatewayHandler>,
    ) -> Result<(), String> {
        let state = GatewayState {
            routes: Arc::new(config.routes.clone()),
            handler,
        };
        let app = build_router(state);

        if let Some(tls_cfg) = config.tls {
            Self::serve_tls(config.bind_addr, app, tls_cfg).await
        } else {
            let listener = tokio::net::TcpListener::bind(config.bind_addr)
                .await
                .map_err(|e| format!("bind failed: {e}"))?;
            Self::serve_with_listener(listener, app).await
        }
    }

    /// 使用已绑定的 listener 启动 plain HTTP（测试友好：绑 :0 后拿实际端口）。
    pub async fn serve_with_listener(
        listener: tokio::net::TcpListener,
        app: Router,
    ) -> Result<(), String> {
        axum::serve(listener, app)
            .await
            .map_err(|e| format!("serve error: {e}"))
    }

    async fn serve_tls(addr: SocketAddr, app: Router, tls: TlsConfig) -> Result<(), String> {
        use rustls::ServerConfig;
        use rustls_pemfile::{certs, private_key};
        use std::fs::File;
        use std::io::BufReader;
        use tokio_rustls::TlsAcceptor;
        use hyper::server::conn::http1;
        use hyper_util::rt::TokioIo;
        use tower::Service;

        // 加载 cert chain
        let cert_file = File::open(&tls.cert_pem_path)
            .map_err(|e| format!("open cert: {e}"))?;
        let certs: Vec<_> = certs(&mut BufReader::new(cert_file))
            .collect::<Result<_, _>>()
            .map_err(|e| format!("parse certs: {e}"))?;

        // 加载 private key
        let key_file = File::open(&tls.key_pem_path)
            .map_err(|e| format!("open key: {e}"))?;
        let key = private_key(&mut BufReader::new(key_file))
            .map_err(|e| format!("parse key: {e}"))?
            .ok_or_else(|| "no private key found in PEM file".to_string())?;

        let tls_config = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .map_err(|e| format!("TLS config error: {e}"))?;

        let acceptor = TlsAcceptor::from(Arc::new(tls_config));
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(|e| format!("bind failed: {e}"))?;

        loop {
            let (stream, _peer) = listener.accept().await
                .map_err(|e| format!("accept error: {e}"))?;
            let acceptor = acceptor.clone();
            let svc = app.clone();
            tokio::spawn(async move {
                let Ok(tls_stream) = acceptor.accept(stream).await else { return };
                let io = TokioIo::new(tls_stream);
                let _ = http1::Builder::new()
                    .serve_connection(io, hyper::service::service_fn(move |req| {
                        let svc = svc.clone();
                        async move { svc.clone().call(req).await }
                    }))
                    .await;
            });
        }
    }
}

// ──────────────────────────────────────────
//  smoke 测试
// ──────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct EchoHandler;

    #[async_trait]
    impl GatewayHandler for EchoHandler {
        async fn handle(&self, _method: &str, _path: &str, _body: Vec<u8>) -> (u16, Vec<u8>) {
            (200, b"ok".to_vec())
        }
    }

    /// smoke: plain HTTP，bind :0（无竞态），GET /，期望 200 "ok"
    #[tokio::test]
    async fn gateway_plain_http_smoke() {
        // 绑 :0 让 OS 分配空闲端口，拿到实际地址后直接传给 serve_with_listener
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let routes = vec![RouteSpec { method: "GET".into(), path: "/".into() }];
        let state = GatewayState {
            routes: Arc::new(routes),
            handler: Arc::new(EchoHandler),
        };
        let app = build_router(state);

        // 后台跑 gateway（listener 所有权移入）
        tokio::spawn(InboundGateway::serve_with_listener(listener, app));

        // 给服务一点时间起来（通常 <1 ms，给 10 ms 足够）
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;

        let url = format!("http://{}/", addr);
        let resp = reqwest::Client::new()
            .get(&url)
            .send()
            .await
            .expect("request failed");

        assert_eq!(resp.status().as_u16(), 200);
        let body = resp.text().await.unwrap();
        assert_eq!(body, "ok");
    }

    /// smoke: 路由未命中返回 404
    #[tokio::test]
    async fn gateway_unmatched_route_returns_404() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let routes = vec![RouteSpec { method: "POST".into(), path: "/invoke".into() }];
        let state = GatewayState {
            routes: Arc::new(routes),
            handler: Arc::new(EchoHandler),
        };
        let app = build_router(state);
        tokio::spawn(InboundGateway::serve_with_listener(listener, app));
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;

        let url = format!("http://{}/missing", addr);
        let resp = reqwest::Client::new().get(&url).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 404);
    }

    /// smoke: POST 路由命中 handler，body 透传
    #[tokio::test]
    async fn gateway_post_route_hits_handler() {
        struct BodyEchoHandler;
        #[async_trait]
        impl GatewayHandler for BodyEchoHandler {
            async fn handle(&self, _m: &str, _p: &str, body: Vec<u8>) -> (u16, Vec<u8>) {
                (200, body) // echo body back
            }
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let routes = vec![RouteSpec { method: "POST".into(), path: "/invoke".into() }];
        let state = GatewayState {
            routes: Arc::new(routes),
            handler: Arc::new(BodyEchoHandler),
        };
        let app = build_router(state);
        tokio::spawn(InboundGateway::serve_with_listener(listener, app));
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;

        let url = format!("http://{}/invoke", addr);
        let resp = reqwest::Client::new()
            .post(&url)
            .body("hello gateway")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let body = resp.text().await.unwrap();
        assert_eq!(body, "hello gateway");
    }
}
