//! 最小 MCP (Model Context Protocol) stdio 客户端。
//!
//! 让 AgentX agent 接入外部 MCP server 工具生态（服务自己 + 企业OS + 客户 + 开发者生态，
//! 符 V3.2 自主驱动 + V5.0「agent 对工具有自主调动权限」）。
//!
//! 协议：JSON-RPC 2.0 over stdio（每条消息单行 JSON + `\n`），protocolVersion `2024-11-05`。
//! 握手序列：spawn server → initialize → initialized notification → tools/list / tools/call /
//! resources/list / resources/read。
//!
//! 设计取舍：每次工具调用 spawn 一个短生命周期 server 进程、跑完一轮握手+请求即退出
//! （无常驻连接池）。对 agent 对话场景（低频、按需）足够，且实现简单、无连接状态泄漏。
//! 后续若需高频可加常驻连接池，接口不变。
//!
//! 安全：server 配置由 agent 本地 `mcp/servers.json` 显式登记（不接受对话里临时任意 command），
//! 避免 LLM 被诱导 spawn 任意进程。command 来自 owner 预配置的白名单。

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const MCP_HANDSHAKE_TIMEOUT_SECS: u64 = 30;

#[derive(Debug)]
pub enum McpError {
    NotConfigured(String),
    Spawn(String),
    Io(String),
    Protocol(String),
    Timeout(String),
    ServerError { code: i64, message: String },
}

impl std::fmt::Display for McpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConfigured(m) => write!(f, "mcp not configured: {m}"),
            Self::Spawn(m) => write!(f, "mcp server spawn failed: {m}"),
            Self::Io(m) => write!(f, "mcp io error: {m}"),
            Self::Protocol(m) => write!(f, "mcp protocol error: {m}"),
            Self::Timeout(m) => write!(f, "mcp timeout: {m}"),
            Self::ServerError { code, message } => {
                write!(f, "mcp server error {code}: {message}")
            }
        }
    }
}

impl std::error::Error for McpError {}

/// 一个 stdio MCP server 的配置（来自 agent 本地 mcp/servers.json）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerConfig {
    /// server 标识名（agent 用它指定调哪个 server）。
    pub name: String,
    /// 可执行命令（owner 预配置，白名单语义）。
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
}

/// 从 `storage_path/mcp/servers.json` 读 MCP server 配置表。
/// 文件格式: `{"servers": [{"name","command","args","env"}, ...]}` 或直接数组。
/// 不存在 → 空表（agent 未配置任何 MCP server）。
pub fn load_mcp_servers(storage_path: &PathBuf) -> Vec<McpServerConfig> {
    let path = storage_path.join("mcp").join("servers.json");
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    let list = value
        .get("servers")
        .cloned()
        .unwrap_or_else(|| value.clone());
    serde_json::from_value::<Vec<McpServerConfig>>(list).unwrap_or_default()
}

pub fn find_mcp_server(storage_path: &PathBuf, name: &str) -> Option<McpServerConfig> {
    load_mcp_servers(storage_path)
        .into_iter()
        .find(|s| s.name == name)
}

/// 一次性 MCP stdio 会话：spawn → initialize → initialized → 执行一个请求 → 关闭。
pub struct McpStdioSession {
    child: Child,
    /// 持有 stdout 的行读取器（initialize 与后续请求共用同一读取器，不可重复 take stdout）。
    reader: BufReader<std::process::ChildStdout>,
    next_id: i64,
}

impl McpStdioSession {
    /// spawn server 并完成 initialize 握手。
    pub fn connect(config: &McpServerConfig) -> Result<Self, McpError> {
        if config.command.trim().is_empty() {
            return Err(McpError::NotConfigured("empty command".into()));
        }
        let mut cmd = Command::new(&config.command);
        cmd.args(&config.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in &config.env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().map_err(|e| McpError::Spawn(e.to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| McpError::Io("server stdout unavailable".into()))?;
        let mut session = Self {
            child,
            reader: BufReader::new(stdout),
            next_id: 1,
        };
        session.initialize()?;
        Ok(session)
    }

    fn initialize(&mut self) -> Result<(), McpError> {
        let init = self.request(
            "initialize",
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": { "roots": {} },
                "clientInfo": { "name": "agentx", "version": env!("CARGO_PKG_VERSION") },
            }),
        )?;
        let _ = init; // serverInfo/capabilities 可记录，这里不强校验。
        // initialized notification（无 id，不等响应）。
        self.notify("notifications/initialized", json!({}))
    }

    /// 发一个 JSON-RPC 请求并阻塞读对应 id 的响应（带握手超时）。
    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, McpError> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        self.write_line(&msg)?;
        self.read_response_for(id)
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), McpError> {
        let msg = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        self.write_line(&msg)
    }

    fn write_line(&mut self, msg: &Value) -> Result<(), McpError> {
        let stdin = self
            .child
            .stdin
            .as_mut()
            .ok_or_else(|| McpError::Io("server stdin closed".into()))?;
        let line = serde_json::to_string(msg).map_err(|e| McpError::Protocol(e.to_string()))?;
        stdin
            .write_all(line.as_bytes())
            .and_then(|_| stdin.write_all(b"\n"))
            .and_then(|_| stdin.flush())
            .map_err(|e| McpError::Io(e.to_string()))
    }

    /// 逐行读 stdout，跳过通知/不匹配 id 的帧，直到拿到目标 id 的响应或超时。
    ///
    /// 🔴 看门狗解阻塞：`BufReader::read_line` 是**阻塞**管道读·server spawn 后若一行都不写，
    /// read_line 永久阻塞·下面的 deadline 检查（在 read_line 之前）永不再触发 → runtime 被卡死。
    /// 修：起一个看门狗线程·到 deadline 仍未取消就杀掉 server 子进程（Linux kill -9），
    /// 子进程死 → read_line 因 EOF（Ok(0)）解阻塞返错。Drop guard 保证响应及时到达时取消看门狗。
    fn read_response_for(&mut self, want_id: i64) -> Result<Value, McpError> {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let deadline = Instant::now() + Duration::from_secs(MCP_HANDSHAKE_TIMEOUT_SECS);

        let cancel = Arc::new(AtomicBool::new(false));
        let pid = self.child.id();
        let wd_cancel = cancel.clone();
        std::thread::spawn(move || {
            let dl = Instant::now() + Duration::from_secs(MCP_HANDSHAKE_TIMEOUT_SECS + 1);
            while Instant::now() < dl {
                if wd_cancel.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            if !wd_cancel.load(Ordering::Relaxed) {
                // 超时未取消 → 杀 server 进程（AgentOS X = Linux）让阻塞的 read_line 解阻塞。
                let _ = std::process::Command::new("kill")
                    .args(["-9", &pid.to_string()])
                    .status();
            }
        });
        // 任何返回路径都取消看门狗（响应及时到达时不误杀）。
        struct CancelOnDrop(Arc<AtomicBool>);
        impl Drop for CancelOnDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let _wd_guard = CancelOnDrop(cancel);

        loop {
            if Instant::now() > deadline {
                return Err(McpError::Timeout(format!("no response for id {want_id}")));
            }
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) => return Err(McpError::Protocol("server closed stdout (EOF)".into())),
                Ok(_) => {}
                Err(e) => return Err(McpError::Io(e.to_string())),
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                continue; // 非 JSON 行（server 噪声）跳过。
            };
            // 只认匹配 id 的响应；通知/其它 id 跳过。
            if value.get("id").and_then(|v| v.as_i64()) != Some(want_id) {
                continue;
            }
            if let Some(err) = value.get("error") {
                let code = err.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
                let message = err
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string();
                return Err(McpError::ServerError { code, message });
            }
            return Ok(value.get("result").cloned().unwrap_or(Value::Null));
        }
    }
}

impl Drop for McpStdioSession {
    fn drop(&mut self) {
        // 一次性会话：结束时杀掉子进程，避免僵尸。
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 便捷：连一个 server 跑一个请求即关（list_tools / call_tool 等都走这个）。
pub fn one_shot(config: &McpServerConfig, method: &str, params: Value) -> Result<Value, McpError> {
    let mut session = McpStdioSession::connect(config)?;
    session.request(method, params)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_mcp_servers_absent_returns_empty() {
        let dir = tempfile::tempdir().unwrap();
        let servers = load_mcp_servers(&dir.path().to_path_buf());
        assert!(servers.is_empty());
    }

    #[test]
    fn load_mcp_servers_parses_servers_array() {
        let dir = tempfile::tempdir().unwrap();
        let mcp_dir = dir.path().join("mcp");
        std::fs::create_dir_all(&mcp_dir).unwrap();
        std::fs::write(
            mcp_dir.join("servers.json"),
            r#"{"servers":[{"name":"fs","command":"mcp-server-fs","args":["/tmp"]}]}"#,
        )
        .unwrap();
        let servers = load_mcp_servers(&dir.path().to_path_buf());
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].name, "fs");
        assert_eq!(servers[0].command, "mcp-server-fs");
        assert_eq!(servers[0].args, vec!["/tmp"]);
    }

    #[test]
    fn load_mcp_servers_accepts_bare_array() {
        let dir = tempfile::tempdir().unwrap();
        let mcp_dir = dir.path().join("mcp");
        std::fs::create_dir_all(&mcp_dir).unwrap();
        std::fs::write(
            mcp_dir.join("servers.json"),
            r#"[{"name":"a","command":"cmd-a"},{"name":"b","command":"cmd-b"}]"#,
        )
        .unwrap();
        let servers = load_mcp_servers(&dir.path().to_path_buf());
        assert_eq!(servers.len(), 2);
    }

    #[test]
    fn find_mcp_server_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let mcp_dir = dir.path().join("mcp");
        std::fs::create_dir_all(&mcp_dir).unwrap();
        std::fs::write(
            mcp_dir.join("servers.json"),
            r#"{"servers":[{"name":"fs","command":"x"}]}"#,
        )
        .unwrap();
        assert!(find_mcp_server(&dir.path().to_path_buf(), "fs").is_some());
        assert!(find_mcp_server(&dir.path().to_path_buf(), "nope").is_none());
    }

    #[test]
    fn connect_empty_command_fails() {
        let cfg = McpServerConfig {
            name: "bad".into(),
            command: "".into(),
            args: vec![],
            env: HashMap::new(),
        };
        assert!(matches!(
            McpStdioSession::connect(&cfg),
            Err(McpError::NotConfigured(_))
        ));
    }

    #[test]
    fn connect_nonexistent_command_fails() {
        let cfg = McpServerConfig {
            name: "ghost".into(),
            command: "/nonexistent/agentx-mcp-xyz".into(),
            args: vec![],
            env: HashMap::new(),
        };
        assert!(matches!(
            McpStdioSession::connect(&cfg),
            Err(McpError::Spawn(_))
        ));
    }
}
