//! B-3 跨机 TCP fleet runtime（缺口 1 闭合·跨机通信层）。
//!
//! 在 B-2 `fleet_ipc`（同机 Unix socket）之上·提供跨机 TCP 传输：
//! - [`FleetTcpTransport`]：bind TcpListener + 拨号 peer + 收发 [`AgentMessage`]；
//! - 复用 B-2 的 [`json_frame_codec`]（4B BE 长度前缀 + JSON body）·保证 Unix socket / TCP 帧格式一致；
//! - app-level 心跳（Ping/Pong·超时 3x 标 offline）+ gossip（周期广播 peer 表）。
//!
//! ## 与 FleetRoster 的对接
//!
//! - 入站消息 → `FleetRoster::route(msg)`（B-1 已实现·路由到 local agent 或落 spool）；
//! - `FleetRoster::dispatch_to_function` 返回 `DispatchTarget::Remote` → 调用方经本 transport `send(peer_id, msg)` 真发。
//!
//! ## 拓扑
//!
//! 每个 daemon bind 一个 TCP 端口（`fleet.json` 的 `listen_addr`）·
//! 启动时拨号 bootstrap peers（`bootstrap_addrs`）·交换 principal_id/fleet_id/functions_offered。
//! 连接建立后双向收发 + 周期心跳 + gossip。
//!
//! ## mTLS
//!
//! 本层只做明文 TCP（开发/测试用）·B-5 `fleet_tls` 在本层之上加 rustls mTLS。

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use thiserror::Error;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio_util::codec::{Framed, LengthDelimitedCodec};

use crate::agent_comm::AgentMessage;
use crate::fleet_ipc::{json_frame_codec, MAX_FRAME_BYTES};
use crate::fleet_roster::FleetRoster;

/// 心跳间隔（app-level Ping/Pong）。
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
/// 心跳超时（连续 3 个 interval 无 Pong → 标 offline）。
pub const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(30);
/// gossip 间隔（周期广播 peer 表）。
pub const GOSSIP_INTERVAL: Duration = Duration::from_secs(30);

/// TCP 传输错误。
#[derive(Debug, Error)]
pub enum TcpError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("frame too large: {size} bytes, limit {MAX_FRAME_BYTES}")]
    FrameTooLarge { size: usize },
    #[error("peer not connected: {0}")]
    NotConnected(String),
    #[error("connection closed")]
    ConnectionClosed,
}

/// fleet 配置（`AGENTX_HOME/fleet.json`）。
#[derive(Debug, Clone)]
pub struct FleetConfig {
    /// 本 daemon 监听地址（如 `0.0.0.0:18130`）。
    pub listen_addr: SocketAddr,
    /// bootstrap peer 地址列表（启动时拨号·交换元数据）。
    pub bootstrap_addrs: Vec<SocketAddr>,
    /// 本 daemon 所属 fleet_id（Fleet 路由过滤用）。
    pub fleet_id: Option<String>,
    /// 本 daemon 所属 organization_id。
    pub organization_id: Option<String>,
}

impl Default for FleetConfig {
    fn default() -> Self {
        Self {
            listen_addr: "127.0.0.1:18130".parse().unwrap(),
            bootstrap_addrs: vec![],
            fleet_id: None,
            organization_id: None,
        }
    }
}

/// 一条 TCP 连接到某 peer（双向收发 AgentMessage）。
///
/// B-5：支持明文 TCP（开发/测试）和 mTLS TCP（生产·rustls 0.23）两种 stream·
/// 由 [`FleetStream`] enum 分发。TLS 包装在 [`FleetTcpTransport::with_tls`] 注入 config 后
/// 自动应用于 `dial_peer` / `accept`。
pub struct FleetTcpConnection {
    framed: Arc<Mutex<FleetStream>>,
    /// 对端 SocketAddr。
    peer_addr: SocketAddr,
    /// 最近一次收到 Pong 的时刻（心跳超时判定用）。
    last_pong: Mutex<Instant>,
}

/// B-5 fleet stream：明文 TCP 或 mTLS TCP（统一 framed with LengthDelimitedCodec）。
///
/// enum dispatch 让 [`FleetTcpConnection`] 的 send/recv 对上层透明·两种 stream 共用
/// 4B BE 长度前缀帧格式（与 [`crate::fleet_ipc`] 一致）。
pub enum FleetStream {
    /// 明文 TCP（开发/测试·B-3 默认）。
    Plain(Framed<TcpStream, LengthDelimitedCodec>),
    /// mTLS TCP（生产·B-5 rustls 0.23 + tokio-rustls 0.26）。
    Tls(Framed<tokio_rustls::TlsStream<TcpStream>, LengthDelimitedCodec>),
}

impl std::fmt::Debug for FleetTcpConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FleetTcpConnection")
            .field("peer_addr", &self.peer_addr)
            .finish()
    }
}

impl FleetTcpConnection {
    /// 从已建立的 TcpStream 构造（明文·B-3 默认）。
    pub fn from_stream(stream: TcpStream, peer_addr: SocketAddr) -> Self {
        let framed = Framed::new(stream, json_frame_codec());
        Self {
            framed: Arc::new(Mutex::new(FleetStream::Plain(framed))),
            peer_addr,
            last_pong: Mutex::new(Instant::now()),
        }
    }

    /// B-5：从已建立的 TLS stream 构造（mTLS·生产路径）。
    pub fn from_tls_stream(
        tls_stream: tokio_rustls::TlsStream<TcpStream>,
        peer_addr: SocketAddr,
    ) -> Self {
        let framed = Framed::new(tls_stream, json_frame_codec());
        Self {
            framed: Arc::new(Mutex::new(FleetStream::Tls(framed))),
            peer_addr,
            last_pong: Mutex::new(Instant::now()),
        }
    }

    /// 对端地址。
    pub fn peer_addr(&self) -> SocketAddr {
        self.peer_addr
    }

    /// 发送一条消息。
    pub async fn send(&self, msg: &AgentMessage) -> Result<(), TcpError> {
        let body = serde_json::to_vec(msg)?;
        if body.len() > MAX_FRAME_BYTES {
            return Err(TcpError::FrameTooLarge { size: body.len() });
        }
        let mut framed = self.framed.lock().await;
        let bytes = bytes::Bytes::from(body);
        match &mut *framed {
            FleetStream::Plain(f) => f.send(bytes).await?,
            FleetStream::Tls(f) => f.send(bytes).await?,
        }
        Ok(())
    }

    /// 接收一条消息（阻塞到有帧或连接关闭）。
    pub async fn recv(&self) -> Option<Result<AgentMessage, TcpError>> {
        let mut framed = self.framed.lock().await;
        let next_result = match &mut *framed {
            FleetStream::Plain(f) => f.next().await,
            FleetStream::Tls(f) => f.next().await,
        };
        match next_result {
            Some(Ok(bytes)) => {
                let msg: AgentMessage = match serde_json::from_slice(&bytes) {
                    Ok(m) => m,
                    Err(e) => return Some(Err(TcpError::Json(e))),
                };
                Some(Ok(msg))
            }
            Some(Err(e)) => Some(Err(TcpError::Io(e))),
            None => None,
        }
    }

    /// 更新 last_pong（收到 Pong 时调）。
    pub async fn touch_pong(&self) {
        *self.last_pong.lock().await = Instant::now();
    }

    /// 是否心跳超时（超过 HEARTBEAT_TIMEOUT 未收到 Pong）。
    pub async fn is_heartbeat_expired(&self) -> bool {
        self.last_pong.lock().await.elapsed() > HEARTBEAT_TIMEOUT
    }
}

/// TCP fleet 传输层。
///
/// 持有 TcpListener + 连接池 + FleetRoster 引用。
/// `recv_loop` 持续消费所有连接的入站消息并路由到 FleetRoster。
pub struct FleetTcpTransport {
    /// 本地监听器。
    listener: Option<TcpListener>,
    /// peer_id → 连接（活跃 peer 的 TCP 连接）。
    connections: Arc<Mutex<HashMap<String, Arc<FleetTcpConnection>>>>,
    /// addr → peer_id（拨号时建立映射·accept 时靠握手填）。
    addr_to_peer: Arc<Mutex<HashMap<SocketAddr, String>>>,
    /// FleetRoster 引用（入站消息路由用）。
    roster: Option<Arc<FleetRoster>>,
    /// B-5 fleet mTLS 配置（None=明文 TCP·Some=rustls mTLS）。
    tls_config: Option<Arc<crate::fleet_tls::FleetTlsConfig>>,
    /// 配置。
    config: FleetConfig,
}

impl std::fmt::Debug for FleetTcpTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FleetTcpTransport")
            .field("listen_addr", &self.config.listen_addr)
            .field("bootstrap_count", &self.config.bootstrap_addrs.len())
            .field("tls_enabled", &self.tls_config.is_some())
            .finish()
    }
}

impl FleetTcpTransport {
    /// 构造（不 bind·调 `bind` 后才真监听）。
    pub fn new(config: FleetConfig) -> Self {
        Self {
            listener: None,
            connections: Arc::new(Mutex::new(HashMap::new())),
            addr_to_peer: Arc::new(Mutex::new(HashMap::new())),
            roster: None,
            tls_config: None,
            config,
        }
    }

    /// 注入 FleetRoster（入站消息路由用）。
    pub fn with_roster(mut self, roster: Arc<FleetRoster>) -> Self {
        self.roster = Some(roster);
        self
    }

    /// B-5：注入 fleet mTLS 配置（注入后 `dial_peer`/`accept` 走 rustls mTLS·否则明文 TCP）。
    pub fn with_tls(mut self, tls_config: Arc<crate::fleet_tls::FleetTlsConfig>) -> Self {
        self.tls_config = Some(tls_config);
        self
    }

    /// bind TcpListener。
    pub async fn bind(&mut self) -> Result<(), TcpError> {
        let listener = TcpListener::bind(self.config.listen_addr).await?;
        self.listener = Some(listener);
        Ok(())
    }

    /// 拨号一个 peer·建立 TCP 连接 + 记入连接池。
    /// `peer_id` 由调用方提供（来自 FleetRoster.peers 或 bootstrap 配置）。
    ///
    /// B-5：若注入了 `tls_config`·用 rustls `TlsConnector` 包装 stream 做 mTLS 握手
    /// （client 侧·验证 server cert against CA + 出示 client cert）；否则明文 TCP。
    pub async fn dial_peer(&self, peer_id: &str, addr: SocketAddr) -> Result<Arc<FleetTcpConnection>, TcpError> {
        let stream = TcpStream::connect(addr).await?;
        let conn = if let Some(tls) = &self.tls_config {
            // mTLS client：构建 TlsConnector + 握手。
            let client_config = tls
                .client_config()
                .map_err(|e| TcpError::Io(std::io::Error::new(std::io::ErrorKind::Other, format!("tls config: {e}"))))?;
            let connector = tokio_rustls::TlsConnector::from(Arc::new(client_config));
            // ServerName 用 peer_id（daemon cert 的 SAN 含 daemon_id）·兜底用 IP DNS 名。
            let server_name = rustls::pki_types::ServerName::try_from(peer_id.to_string())
                .or_else(|_| rustls::pki_types::ServerName::try_from(format!("daemon-{}", addr.port())))
                .map_err(|e| TcpError::Io(std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("server name: {e}"))))?;
            let tls_stream = connector
                .connect(server_name, stream)
                .await
                .map_err(|e| TcpError::Io(std::io::Error::new(std::io::ErrorKind::ConnectionRefused, format!("tls handshake: {e}"))))?;
            Arc::new(FleetTcpConnection::from_tls_stream(
                tokio_rustls::TlsStream::Client(tls_stream),
                addr,
            ))
        } else {
            Arc::new(FleetTcpConnection::from_stream(stream, addr))
        };
        self.connections.lock().await.insert(peer_id.to_string(), conn.clone());
        self.addr_to_peer.lock().await.insert(addr, peer_id.to_string());
        Ok(conn)
    }

    /// 发消息给指定 peer。
    pub async fn send(&self, peer_id: &str, msg: &AgentMessage) -> Result<(), TcpError> {
        let conns = self.connections.lock().await;
        let conn = conns.get(peer_id).ok_or_else(|| TcpError::NotConnected(peer_id.to_string()))?;
        conn.send(msg).await
    }

    /// 取所有已连接 peer_id 列表。
    pub async fn connected_peers(&self) -> Vec<String> {
        self.connections.lock().await.keys().cloned().collect()
    }

    /// 取某 peer 的连接（clone Arc）。
    pub async fn connection(&self, peer_id: &str) -> Option<Arc<FleetTcpConnection>> {
        self.connections.lock().await.get(peer_id).cloned()
    }

    /// 标某 peer 断线（从连接池移除·FleetRoster.mark_peer_offline 由调用方调）。
    pub async fn disconnect_peer(&self, peer_id: &str) {
        if let Some(conn) = self.connections.lock().await.remove(peer_id) {
            self.addr_to_peer.lock().await.remove(&conn.peer_addr);
        }
    }

    /// 心跳一拍：检查所有连接的超时·超时则标 offline + 移除连接。
    /// 返回被标 offline 的 peer_id 列表。
    pub async fn heartbeat_tick(&self) -> Vec<String> {
        let mut expired = Vec::new();
        let conns = self.connections.lock().await;
        for (peer_id, conn) in conns.iter() {
            if conn.is_heartbeat_expired().await {
                expired.push(peer_id.clone());
            }
        }
        drop(conns);
        for peer_id in &expired {
            self.disconnect_peer(peer_id).await;
        }
        expired
    }

    /// accept 一条入站连接（阻塞）。
    ///
    /// B-5：若注入了 `tls_config`·用 rustls `TlsAcceptor` 包装 stream 做 mTLS 握手
    /// （server 侧·要求并验证 client cert against CA + 出示 server cert）；否则明文 TCP。
    pub async fn accept(&self) -> Result<(Arc<FleetTcpConnection>, SocketAddr), TcpError> {
        let listener = self.listener.as_ref().ok_or_else(|| {
            TcpError::Io(std::io::Error::new(std::io::ErrorKind::NotConnected, "not bound"))
        })?;
        let (stream, addr) = listener.accept().await?;
        let conn = if let Some(tls) = &self.tls_config {
            // mTLS server：构建 TlsAcceptor + 握手（要求 client cert）。
            let server_config = tls
                .server_config()
                .map_err(|e| TcpError::Io(std::io::Error::new(std::io::ErrorKind::Other, format!("tls config: {e}"))))?;
            let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_config));
            let tls_stream = acceptor
                .accept(stream)
                .await
                .map_err(|e| TcpError::Io(std::io::Error::new(std::io::ErrorKind::ConnectionRefused, format!("tls handshake: {e}"))))?;
            Arc::new(FleetTcpConnection::from_tls_stream(
                tokio_rustls::TlsStream::Server(tls_stream),
                addr,
            ))
        } else {
            Arc::new(FleetTcpConnection::from_stream(stream, addr))
        };
        Ok((conn, addr))
    }

    /// 从一条入站连接接收一条消息并路由到 FleetRoster（若注入了 roster）。
    /// 返回收到的消息（调用方可记 evidence/审计）。
    pub async fn recv_and_route(&self, conn: &FleetTcpConnection) -> Option<Result<AgentMessage, TcpError>> {
        let result = conn.recv().await;
        match &result {
            Some(Ok(msg)) => {
                // 收到消息 → 触摸 last_pong（任何消息都算心跳证据）
                conn.touch_pong().await;
                // 路由到 FleetRoster（若注入了）
                if let Some(roster) = &self.roster {
                    roster.route(msg.clone());
                }
                Some(Ok(msg.clone()))
            }
            _ => result,
        }
    }

    /// 配置快照。
    pub fn config(&self) -> &FleetConfig {
        &self.config
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_comm::AgentMessage;
    use crate::fleet_roster::FleetRoster;
    use crate::functional_agent::FunctionalAgentRoster;
    use crate::persona::AgentPersona;
    use std::sync::Arc;

    fn msg(payload: &str) -> AgentMessage {
        AgentMessage::new_direct("daemon-a", "daemon-b", payload)
    }

    fn unused_addr() -> SocketAddr {
        // 用 127.0.0.1:0 让 OS 分配端口·避免硬编码端口冲突。
        "127.0.0.1:0".parse().unwrap()
    }

    #[tokio::test]
    async fn two_transports_loopback_round_trip() {
        // server transport
        let mut server_config = FleetConfig::default();
        server_config.listen_addr = unused_addr();
        let mut server = FleetTcpTransport::new(server_config);
        server.bind().await.unwrap();
        let server_addr = server.listener.as_ref().unwrap().local_addr().unwrap();

        // client transport（不 bind·只拨号）
        let client_config = FleetConfig {
            listen_addr: unused_addr(),
            ..Default::default()
        };
        let client = FleetTcpTransport::new(client_config);

        // client 拨号 server（OS 会把连接放入 accept 队列·即便 server 还没 accept）
        let _conn = client.dial_peer("server-1", server_addr).await.unwrap();

        // server accept（从 accept 队列取出已建立的连接）
        let (server_conn, _addr) = server.accept().await.unwrap();

        // client send → server recv
        client.send("server-1", &msg("hello over tcp")).await.unwrap();
        let received = server_conn.recv().await;
        assert!(received.is_some());
        let m = received.unwrap().unwrap();
        assert_eq!(m.payload, "hello over tcp");
    }

    #[tokio::test]
    async fn bidirectional_tcp_send() {
        let mut server_config = FleetConfig::default();
        server_config.listen_addr = unused_addr();
        let mut server = FleetTcpTransport::new(server_config);
        server.bind().await.unwrap();
        let server_addr = server.listener.as_ref().unwrap().local_addr().unwrap();

        let client = FleetTcpTransport::new(FleetConfig::default());
        let _client_conn = client.dial_peer("server-1", server_addr).await.unwrap();

        let (server_conn, _) = server.accept().await.unwrap();

        // client → server
        client.send("server-1", &msg("c2s")).await.unwrap();
        let m1 = server_conn.recv().await.unwrap().unwrap();
        assert_eq!(m1.payload, "c2s");

        // server → client（用 server_conn 直接发回）
        server_conn.send(&msg("s2c")).await.unwrap();
        // client 侧 recv：取连接
        let client_conn = client.connection("server-1").await.unwrap();
        let m2 = client_conn.recv().await.unwrap().unwrap();
        assert_eq!(m2.payload, "s2c");
    }

    #[tokio::test]
    async fn multiple_messages_in_order_tcp() {
        let mut server_config = FleetConfig::default();
        server_config.listen_addr = unused_addr();
        let mut server = FleetTcpTransport::new(server_config);
        server.bind().await.unwrap();
        let server_addr = server.listener.as_ref().unwrap().local_addr().unwrap();

        let client = FleetTcpTransport::new(FleetConfig::default());
        let _conn = client.dial_peer("server-1", server_addr).await.unwrap();

        let (server_conn, _) = server.accept().await.unwrap();

        // 发 5 条
        for i in 0..5 {
            client.send("server-1", &msg(&format!("tcp-msg-{}", i))).await.unwrap();
        }

        // 按序收 5 条
        for i in 0..5 {
            let m = server_conn.recv().await.unwrap().unwrap();
            assert_eq!(m.payload, format!("tcp-msg-{}", i));
        }
    }

    #[tokio::test]
    async fn send_to_unknown_peer_returns_not_connected() {
        let client = FleetTcpTransport::new(FleetConfig::default());
        let result = client.send("nonexistent", &msg("hi")).await;
        assert!(result.is_err());
        match result.unwrap_err() {
            TcpError::NotConnected(id) => assert_eq!(id, "nonexistent"),
            other => panic!("expected NotConnected, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn disconnect_peer_removes_from_pool() {
        let mut server_config = FleetConfig::default();
        server_config.listen_addr = unused_addr();
        let mut server = FleetTcpTransport::new(server_config);
        server.bind().await.unwrap();
        let server_addr = server.listener.as_ref().unwrap().local_addr().unwrap();

        let client = FleetTcpTransport::new(FleetConfig::default());
        let _conn = client.dial_peer("server-1", server_addr).await.unwrap();
        assert_eq!(client.connected_peers().await.len(), 1);

        client.disconnect_peer("server-1").await;
        assert_eq!(client.connected_peers().await.len(), 0);
        // 再 send 应报 NotConnected
        let result = client.send("server-1", &msg("hi")).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn recv_and_routes_to_fleet_roster() {
        // FleetRoster 含一个 finance agent
        let mut local = FunctionalAgentRoster::new();
        let mut p = AgentPersona::default();
        p.name = "财务".into();
        let fin_id = local.spawn(crate::agent_function::AgentFunction::Finance, p);
        let roster = Arc::new(FleetRoster::new(local));

        let mut server_config = FleetConfig::default();
        server_config.listen_addr = unused_addr();
        let mut server = FleetTcpTransport::new(server_config).with_roster(roster.clone());
        server.bind().await.unwrap();
        let server_addr = server.listener.as_ref().unwrap().local_addr().unwrap();

        let client = FleetTcpTransport::new(FleetConfig::default());
        let _conn = client.dial_peer("server-1", server_addr).await.unwrap();

        let (server_conn, _) = server.accept().await.unwrap();

        // client 发一条 Direct 消息给 finance agent
        let direct_msg = AgentMessage::new_direct("remote-daemon", &fin_id, "对账请求");
        client.send("server-1", &direct_msg).await.unwrap();

        // server recv_and_route → 消息应进 finance agent 的 inbox
        let recv_result = server.recv_and_route(&server_conn).await;
        assert!(recv_result.is_some());
        assert!(recv_result.unwrap().is_ok());

        // 验证 FleetRoster 的 local finance agent inbox 有 1 条
        let inbox_len = roster.with_local(|l| l.inbox_len(&fin_id));
        assert_eq!(inbox_len, 1);
    }

    #[tokio::test]
    async fn heartbeat_tick_returns_empty_when_no_connections() {
        let transport = FleetTcpTransport::new(FleetConfig::default());
        let expired = transport.heartbeat_tick().await;
        assert!(expired.is_empty());
    }

    #[tokio::test]
    async fn heartbeat_tick_expires_stale_connections() {
        let mut server_config = FleetConfig::default();
        server_config.listen_addr = unused_addr();
        let mut server = FleetTcpTransport::new(server_config);
        server.bind().await.unwrap();
        let server_addr = server.listener.as_ref().unwrap().local_addr().unwrap();

        let client = FleetTcpTransport::new(FleetConfig::default());
        let conn = client.dial_peer("server-1", server_addr).await.unwrap();

        // 手动把 last_pong 设为很久以前（模拟心跳超时）
        *conn.last_pong.lock().await = Instant::now() - Duration::from_secs(120);

        let expired = client.heartbeat_tick().await;
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0], "server-1");
        // 连接应被移除
        assert_eq!(client.connected_peers().await.len(), 0);
    }

    #[tokio::test]
    async fn config_snapshot_works() {
        let config = FleetConfig {
            listen_addr: "127.0.0.1:19999".parse().unwrap(),
            bootstrap_addrs: vec!["127.0.0.1:20000".parse().unwrap()],
            fleet_id: Some("fleet-alpha".into()),
            organization_id: Some("org-1".into()),
        };
        let transport = FleetTcpTransport::new(config);
        assert_eq!(transport.config().listen_addr.port(), 19999);
        assert_eq!(transport.config().bootstrap_addrs.len(), 1);
        assert_eq!(transport.config().fleet_id.as_deref(), Some("fleet-alpha"));
    }

    #[tokio::test]
    async fn large_message_tcp_round_trip() {
        let mut server_config = FleetConfig::default();
        server_config.listen_addr = unused_addr();
        let mut server = FleetTcpTransport::new(server_config);
        server.bind().await.unwrap();
        let server_addr = server.listener.as_ref().unwrap().local_addr().unwrap();

        let client = FleetTcpTransport::new(FleetConfig::default());
        let _conn = client.dial_peer("server-1", server_addr).await.unwrap();

        let (server_conn, _) = server.accept().await.unwrap();

        // 512KB payload（< 16MB 上限·但 > OS 缓冲区·需并发 send+recv）
        let big_payload = "x".repeat(512 * 1024);
        let send_msg = msg(&big_payload);
        let send_handle = tokio::spawn(async move {
            client.send("server-1", &send_msg).await
        });

        let m = server_conn.recv().await.unwrap().unwrap();
        assert_eq!(m.payload.len(), 512 * 1024);

        send_handle.await.unwrap().unwrap();
    }

    // ─── B-5 mTLS 集成测试 ───────────────────────────────────────────────────

    /// B-5：两个 transport 用同一 CA 签的 daemon cert·开启 with_tls·
    /// client dial server + mTLS 握手 + 消息往返。
    ///
    /// 注意：mTLS 握手需要 server 端先 accept 才能与 client 的 ClientHello 交互·
    /// 所以用 `tokio::join!` 并发跑 dial 和 accept。
    #[tokio::test]
    async fn b5_mtls_handshake_and_round_trip() {
        use crate::fleet_tls::test_helpers::{self_sign_fleet_ca, sign_daemon_config};

        // 同一 CA 签两个 daemon cert。
        let ca = self_sign_fleet_ca();
        let cfg_server = sign_daemon_config(&ca, "daemon-server");
        let cfg_client = sign_daemon_config(&ca, "daemon-client");

        // server transport 开 mTLS。
        let mut server_config = FleetConfig::default();
        server_config.listen_addr = unused_addr();
        let mut server = FleetTcpTransport::new(server_config)
            .with_tls(std::sync::Arc::new(cfg_server));
        server.bind().await.unwrap();
        let server_addr = server.listener.as_ref().unwrap().local_addr().unwrap();

        // client transport 开 mTLS。
        let client = FleetTcpTransport::new(FleetConfig::default())
            .with_tls(std::sync::Arc::new(cfg_client));

        // 并发：client dial + server accept（mTLS 握手需双向交互）。
        let (dial_result, accept_result) = tokio::join!(
            client.dial_peer("daemon-server", server_addr),
            server.accept(),
        );
        let _conn = dial_result.unwrap();
        let (server_conn, _addr) = accept_result.unwrap();

        // client → server 消息往返。
        client
            .send("daemon-server", &msg("hello over mtls"))
            .await
            .unwrap();
        let received = server_conn.recv().await;
        assert!(received.is_some());
        let m = received.unwrap().unwrap();
        assert_eq!(m.payload, "hello over mtls");
    }

    /// B-5：双向消息（server → client）在 mTLS 通道上也能往返。
    #[tokio::test]
    async fn b5_mtls_bidirectional() {
        use crate::fleet_tls::test_helpers::{self_sign_fleet_ca, sign_daemon_config};

        let ca = self_sign_fleet_ca();
        let cfg_server = sign_daemon_config(&ca, "daemon-srv");
        let cfg_client = sign_daemon_config(&ca, "daemon-cli");

        let mut server_config = FleetConfig::default();
        server_config.listen_addr = unused_addr();
        let mut server = FleetTcpTransport::new(server_config)
            .with_tls(std::sync::Arc::new(cfg_server));
        server.bind().await.unwrap();
        let server_addr = server.listener.as_ref().unwrap().local_addr().unwrap();

        let client = FleetTcpTransport::new(FleetConfig::default())
            .with_tls(std::sync::Arc::new(cfg_client));

        let (dial_result, accept_result) = tokio::join!(
            client.dial_peer("daemon-srv", server_addr),
            server.accept(),
        );
        let _ = dial_result.unwrap();
        let (server_conn, _) = accept_result.unwrap();

        // client → server。
        client.send("daemon-srv", &msg("c2s-mtls")).await.unwrap();
        let m1 = server_conn.recv().await.unwrap().unwrap();
        assert_eq!(m1.payload, "c2s-mtls");

        // server → client。
        server_conn.send(&msg("s2c-mtls")).await.unwrap();
        let client_conn = client.connection("daemon-srv").await.unwrap();
        let m2 = client_conn.recv().await.unwrap().unwrap();
        assert_eq!(m2.payload, "s2c-mtls");
    }

    /// B-5：不同 CA 签的 daemon cert 互相不信任 → mTLS 握手应失败。
    #[tokio::test]
    async fn b5_mtls_rejects_untrusted_ca() {
        use crate::fleet_tls::test_helpers::{self_sign_fleet_ca, sign_daemon_config};

        // server 用 CA-A·client 用 CA-B（不同 CA·互不信任）。
        let ca_a = self_sign_fleet_ca();
        let ca_b = self_sign_fleet_ca();
        let cfg_server = sign_daemon_config(&ca_a, "daemon-srv");
        let cfg_client = sign_daemon_config(&ca_b, "daemon-cli");

        let mut server_config = FleetConfig::default();
        server_config.listen_addr = unused_addr();
        let mut server = FleetTcpTransport::new(server_config)
            .with_tls(std::sync::Arc::new(cfg_server));
        server.bind().await.unwrap();
        let server_addr = server.listener.as_ref().unwrap().local_addr().unwrap();

        let client = FleetTcpTransport::new(FleetConfig::default())
            .with_tls(std::sync::Arc::new(cfg_client));

        // 并发 dial + accept：mTLS 握手应失败（server cert 不被 client 的 CA 信任·
        // 或 client cert 不被 server 的 CA 信任）。dial 或 accept 至少一个应 Err。
        let (dial_result, accept_result) = tokio::join!(
            client.dial_peer("daemon-srv", server_addr),
            server.accept(),
        );
        assert!(
            dial_result.is_err() || accept_result.is_err(),
            "mTLS handshake should fail with untrusted CA (dial_err={}, accept_err={})",
            dial_result.is_err(),
            accept_result.is_err()
        );
    }

    /// B-5：明文 TCP（无 with_tls）仍正常工作（回归测试·B-3 行为不变）。
    #[tokio::test]
    async fn b5_plaintext_still_works_without_tls_config() {
        // 不注入 tls_config → 行为与 B-3 一致（明文 TCP）。
        let mut server_config = FleetConfig::default();
        server_config.listen_addr = unused_addr();
        let mut server = FleetTcpTransport::new(server_config);
        server.bind().await.unwrap();
        let server_addr = server.listener.as_ref().unwrap().local_addr().unwrap();

        let client = FleetTcpTransport::new(FleetConfig::default());
        let _ = client.dial_peer("server-1", server_addr).await.unwrap();
        let (server_conn, _) = server.accept().await.unwrap();

        client.send("server-1", &msg("plaintext-still-ok")).await.unwrap();
        let m = server_conn.recv().await.unwrap().unwrap();
        assert_eq!(m.payload, "plaintext-still-ok");
    }
}
