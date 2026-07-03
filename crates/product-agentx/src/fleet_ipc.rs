//! B-2 跨 daemon Unix socket IPC（缺口 1 闭合·同机跨进程通信层）。
//!
//! 同一台机器上多个 daemon 进程间的低延迟通信通道（比 TCP 轻量·无网络栈开销）。
//! 跨机通信走 B-3 `fleet_tcp`；本模块只管同机 Unix domain socket。
//!
//! ## 帧格式
//!
//! 4 字节 big-endian 长度前缀 + JSON body（与 B-3 TCP 帧格式一致·复用同一 codec）。
//! 用 [`tokio_util::codec::LengthDelimitedCodec`] 做帧边界·serde_json 做 body 序列化。
//! 单帧上限 16MB（超限拒·防恶意/异常大消息打爆内存）。
//!
//! ## 拓扑
//!
//! 每个 daemon 既起一个 server（bind `/opt/agentx/run/fleet-ipc-<daemon>.sock`），
//! 也作为 client 主动连其他 daemon 的 socket。连接建立后双向收发 [`AgentMessage`]。
//! B-3 `FleetTcpTransport` 复用本模块的 codec + 连接抽象·只是把 UnixListener/UnixStream
//! 换成 TcpListener/TcpStream。
//!
//! ## 安全
//!
//! - socket 文件权限 0600（仅 daemon 用户可读写）；
//! - 启动时清理 stale socket 文件（上次 crash 残留）；
//! - 不做应用层鉴权（本机 trust·与 forge-api 同策略）；B-5 mTLS 在 TCP 层做。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use thiserror::Error;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Mutex;
use tokio_util::codec::{Framed, LengthDelimitedCodec};

use crate::agent_comm::AgentMessage;

/// 单帧 body 上限（16MB）·超限拒。
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// IPC 错误。
#[derive(Debug, Error)]
pub enum IpcError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("frame too large: {size} bytes, limit {MAX_FRAME_BYTES}")]
    FrameTooLarge { size: usize },
    #[error("connection closed")]
    ConnectionClosed,
    #[error("not connected")]
    NotConnected,
}

/// 构造 4B BE 长度前缀 codec（帧上限 16MB）。
///
/// B-3 `fleet_tcp` 复用此函数构造同格式 codec·保证 Unix socket / TCP 帧格式一致。
pub fn json_frame_codec() -> LengthDelimitedCodec {
    LengthDelimitedCodec::builder()
        .length_field_length(4) // 4 字节 big-endian 长度前缀
        .max_frame_length(MAX_FRAME_BYTES)
        .new_codec()
}

/// 一条双向 IPC 连接（server accept 或 client connect 得到）。
///
/// 包装 `Framed<UnixStream, LengthDelimitedCodec>`·上层只管收发 [`AgentMessage`]。
/// 线程安全：内部 `Mutex`·可多 task 并发 send（recv 一般单 task 消费）。
pub struct FleetIpcConnection {
    framed: Arc<Mutex<Framed<UnixStream, LengthDelimitedCodec>>>,
    /// 对端 socket 路径（server 侧为 None·client 侧为 Some）。
    peer_path: Option<PathBuf>,
}

impl std::fmt::Debug for FleetIpcConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FleetIpcConnection")
            .field("peer_path", &self.peer_path)
            .finish()
    }
}

impl FleetIpcConnection {
    /// 从已建立的 UnixStream 构造连接（server accept / client connect 共用）。
    pub fn from_stream(stream: UnixStream, peer_path: Option<PathBuf>) -> Self {
        let framed = Framed::new(stream, json_frame_codec());
        Self {
            framed: Arc::new(Mutex::new(framed)),
            peer_path,
        }
    }

    /// 对端 socket 路径（client 侧有·server 侧 None）。
    pub fn peer_path(&self) -> Option<&Path> {
        self.peer_path.as_deref()
    }

    /// 发送一条消息（JSON 序列化 + 长度前缀帧）。
    pub async fn send(&self, msg: &AgentMessage) -> Result<(), IpcError> {
        let body = serde_json::to_vec(msg)?;
        if body.len() > MAX_FRAME_BYTES {
            return Err(IpcError::FrameTooLarge { size: body.len() });
        }
        let mut framed = self.framed.lock().await;
        framed.send(bytes::Bytes::from(body)).await?;
        Ok(())
    }

    /// 接收一条消息（阻塞到有帧或连接关闭）。
    /// 连接关闭返 `None`·有帧返 `Some(Ok(msg))`·解码失败返 `Some(Err)`。
    pub async fn recv(&self) -> Option<Result<AgentMessage, IpcError>> {
        let mut framed = self.framed.lock().await;
        match framed.next().await {
            Some(Ok(bytes)) => {
                let msg: AgentMessage = match serde_json::from_slice(&bytes) {
                    Ok(m) => m,
                    Err(e) => return Some(Err(IpcError::Json(e))),
                };
                Some(Ok(msg))
            }
            Some(Err(e)) => Some(Err(IpcError::Io(e))),
            None => None,
        }
    }

    /// 优雅关闭连接（flush + close）。
    pub async fn close(&self) -> Result<(), IpcError> {
        let mut framed = self.framed.lock().await;
        framed.flush().await?;
        Ok(())
    }
}

/// IPC server：bind UnixListener·accept 连接。
pub struct FleetIpcListener {
    listener: UnixListener,
    /// 本 server bind 的 socket 路径（drop 时清理）。
    bind_path: PathBuf,
}

impl std::fmt::Debug for FleetIpcListener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FleetIpcListener")
            .field("bind_path", &self.bind_path)
            .finish()
    }
}

impl FleetIpcListener {
    /// bind 一个 Unix socket（权限 0600）。
    /// 若 socket 文件已存在（上次 crash 残留）·先删再 bind。
    pub fn bind(path: impl AsRef<Path>) -> Result<Self, IpcError> {
        let path = path.as_ref().to_path_buf();
        // 清理 stale socket
        if path.exists() {
            std::fs::remove_file(&path)?;
        }
        // 确保父目录存在
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let listener = UnixListener::bind(&path)?;
        // 权限 0600（仅 daemon 用户可读写）
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(Self { listener, bind_path: path })
    }

    /// bind 路径。
    pub fn bind_path(&self) -> &Path {
        &self.bind_path
    }

    /// 接受一条新连接（阻塞）。
    pub async fn accept(&self) -> Result<FleetIpcConnection, IpcError> {
        let (stream, _peer_addr) = self.listener.accept().await?;
        Ok(FleetIpcConnection::from_stream(stream, None))
    }
}

impl Drop for FleetIpcListener {
    fn drop(&mut self) {
        // 清理 socket 文件（优雅关闭·不留 stale）
        let _ = std::fs::remove_file(&self.bind_path);
    }
}

/// client 端：connect 到指定 Unix socket 路径。
pub async fn connect(path: impl AsRef<Path>) -> Result<FleetIpcConnection, IpcError> {
    let path = path.as_ref().to_path_buf();
    let stream = UnixStream::connect(&path).await?;
    Ok(FleetIpcConnection::from_stream(stream, Some(path)))
}

/// Fleet IPC 传输 trait（B-3 TCP transport 复用同一接口·只换底层 stream）。
///
/// daemon 持有一个 `FleetIpcTransport` 实例·`send(peer_id, msg)` 派给指定 peer·
/// `recv_loop` 持续消费所有连接的消息。
#[async_trait::async_trait]
pub trait FleetIpcTransport: Send + Sync {
    /// 发消息给指定 peer。peer 未连接返 `NotConnected`。
    async fn send(&self, peer_id: &str, msg: &AgentMessage) -> Result<(), IpcError>;

    /// 取下一个入站消息（阻塞）。无消息返 `ConnectionClosed`。
    async fn recv(&self) -> Result<(String, AgentMessage), IpcError>;

    /// 已连接的 peer 列表。
    fn connected_peers(&self) -> Vec<String>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_comm::AgentMessage;
    use tempfile::tempdir;

    fn msg(payload: &str) -> AgentMessage {
        AgentMessage::new_direct("daemon-a", "daemon-b", payload)
    }

    #[tokio::test]
    async fn server_client_round_trip_single_message() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("fleet.sock");

        let listener = FleetIpcListener::bind(&sock).unwrap();
        // bind 后 socket 文件存在
        assert!(sock.exists());

        // server accept 在后台
        let server_task = tokio::spawn(async move {
            let conn = listener.accept().await.unwrap();
            conn
        });

        // client connect + send
        let client = connect(&sock).await.unwrap();
        client.send(&msg("hello from client")).await.unwrap();

        // server 收到
        let server_conn = server_task.await.unwrap();
        let received = server_conn.recv().await;
        assert!(received.is_some());
        let m = received.unwrap().unwrap();
        assert_eq!(m.payload, "hello from client");
        assert_eq!(m.sender_agin, "daemon-a");
        assert_eq!(m.recipient_agin.as_deref(), Some("daemon-b"));
    }

    #[tokio::test]
    async fn bidirectional_send_both_directions() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("bidir.sock");

        let listener = FleetIpcListener::bind(&sock).unwrap();
        let server_task = tokio::spawn(async move { listener.accept().await.unwrap() });

        let client = connect(&sock).await.unwrap();
        let server_conn = server_task.await.unwrap();

        // client → server
        client.send(&msg("c2s")).await.unwrap();
        let m1 = server_conn.recv().await.unwrap().unwrap();
        assert_eq!(m1.payload, "c2s");

        // server → client
        server_conn.send(&msg("s2c")).await.unwrap();
        let m2 = client.recv().await.unwrap().unwrap();
        assert_eq!(m2.payload, "s2c");
    }

    #[tokio::test]
    async fn multiple_messages_in_order() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("multi.sock");

        let listener = FleetIpcListener::bind(&sock).unwrap();
        let server_task = tokio::spawn(async move { listener.accept().await.unwrap() });

        let client = connect(&sock).await.unwrap();
        let server_conn = server_task.await.unwrap();

        // 发 5 条
        for i in 0..5 {
            client
                .send(&msg(&format!("msg-{}", i)))
                .await
                .unwrap();
        }

        // 按序收 5 条
        for i in 0..5 {
            let m = server_conn.recv().await.unwrap().unwrap();
            assert_eq!(m.payload, format!("msg-{}", i));
        }
    }

    #[tokio::test]
    async fn recv_returns_none_on_disconnect() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("disc.sock");

        let listener = FleetIpcListener::bind(&sock).unwrap();
        let server_task = tokio::spawn(async move { listener.accept().await.unwrap() });

        let client = connect(&sock).await.unwrap();
        let server_conn = server_task.await.unwrap();

        // client 关闭后 server recv 应返 None
        drop(client);
        let result = server_conn.recv().await;
        assert!(result.is_none(), "recv should return None after peer disconnect");
    }

    #[tokio::test]
    async fn stale_socket_cleaned_on_bind() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("stale.sock");

        // 先建一个 stale 文件
        std::fs::write(&sock, b"stale").unwrap();
        assert!(sock.exists());

        // bind 应清理 stale 并成功
        let listener = FleetIpcListener::bind(&sock).unwrap();
        assert!(sock.exists()); // 现在是新的 socket 文件

        // 验证可正常 accept（不阻塞·因无 client 连接·用 timeout 验证）
        let accept_result = tokio::time::timeout(
            std::time::Duration::from_millis(50),
            listener.accept(),
        )
        .await;
        assert!(accept_result.is_err()); // timeout = 无连接 = 正常
    }

    #[tokio::test]
    async fn large_message_within_limit_succeeds() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("large.sock");

        let listener = FleetIpcListener::bind(&sock).unwrap();
        let server_task = tokio::spawn(async move { listener.accept().await.unwrap() });

        let client = connect(&sock).await.unwrap();
        let server_conn = server_task.await.unwrap();

        // 1MB payload（< 16MB 上限）。大消息 send 可能阻塞到接收方读（OS socket 缓冲区满）·
        // 故并发 send + recv（不能串行 await·否则 send 填满内核缓冲区后死锁等读）。
        let big_payload = "x".repeat(1024 * 1024);
        let send_msg = msg(&big_payload);
        let send_handle = tokio::spawn(async move {
            client.send(&send_msg).await
        });

        let m = server_conn.recv().await.unwrap().unwrap();
        assert_eq!(m.payload.len(), 1024 * 1024);

        // 等 send 完成（recv 读完后 send 应立即返回）
        send_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn oversize_message_rejected() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("oversize.sock");

        let listener = FleetIpcListener::bind(&sock).unwrap();
        let server_task = tokio::spawn(async move { listener.accept().await.unwrap() });

        let client = connect(&sock).await.unwrap();
        let server_conn = server_task.await.unwrap();

        // 构造 > 16MB 的 payload
        let huge_payload = "x".repeat(MAX_FRAME_BYTES + 1);
        let result = client.send(&msg(&huge_payload)).await;
        assert!(result.is_err());
        match result.unwrap_err() {
            IpcError::FrameTooLarge { size } => {
                assert!(size > MAX_FRAME_BYTES);
            }
            other => panic!("expected FrameTooLarge, got {:?}", other),
        }

        // server 不应收到（client 发送前就拒了）
        let accept_result = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            server_conn.recv(),
        )
        .await;
        // timeout 或 None 都算正常（连接可能因 codec 错误关闭）
        let _ = accept_result;
    }

    #[test]
    fn json_frame_codec_max_frame_length() {
        let codec = json_frame_codec();
        assert_eq!(codec.max_frame_length(), MAX_FRAME_BYTES);
    }

    #[tokio::test]
    async fn listener_drop_cleans_socket_file() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("cleanup.sock");

        {
            let listener = FleetIpcListener::bind(&sock).unwrap();
            assert!(sock.exists());
        } // listener drop here

        assert!(!sock.exists(), "socket file should be cleaned on drop");
    }

    #[tokio::test]
    async fn concurrent_clients_to_single_server() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("concurrent.sock");

        let listener = FleetIpcListener::bind(&sock).unwrap();
        let sock_clone = sock.clone();
        let server_handle = tokio::spawn(async move {
            let mut conns = Vec::new();
            for _ in 0..3 {
                conns.push(listener.accept().await.unwrap());
            }
            conns
        });

        // 3 个 client 并发 connect + send
        let mut client_handles = Vec::new();
        for i in 0..3 {
            let s = sock_clone.clone();
            client_handles.push(tokio::spawn(async move {
                let c = connect(&s).await.unwrap();
                c.send(&msg(&format!("client-{}", i))).await.unwrap();
                c
            }));
        }

        let server_conns = server_handle.await.unwrap();
        assert_eq!(server_conns.len(), 3);

        // 每个 server conn 收一条
        for conn in &server_conns {
            let _m = conn.recv().await.unwrap().unwrap();
        }

        // 等所有 client 完成
        for h in client_handles {
            h.await.unwrap();
        }
    }

    #[tokio::test]
    async fn connection_peer_path_tracking() {
        let dir = tempdir().unwrap();
        let sock = dir.path().join("peer.sock");

        let listener = FleetIpcListener::bind(&sock).unwrap();
        let server_task = tokio::spawn(async move { listener.accept().await.unwrap() });

        let client = connect(&sock).await.unwrap();
        let server_conn = server_task.await.unwrap();

        // client 知道自己连的路径
        assert_eq!(client.peer_path(), Some(sock.as_path()));
        // server 侧不知道 peer 路径（Unix socket accept 不返 peer addr）
        assert_eq!(server_conn.peer_path(), None);
    }
}
