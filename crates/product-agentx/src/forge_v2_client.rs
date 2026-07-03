//! A-2 ForgeV2Client：Forge V2 API 的 Rust HTTP 客户端（缺口 2 闭合·客户端层）。
//!
//! 连接本机 127.0.0.1:18120 的内置 forge-api（A-1 烤 ISO 后随 ISO 启动），提供：
//! - `task_command`：发送 7 类命令（open/discuss/submit/accept/reject/assign/close）；
//! - `inbox_list`：拉取本 actor 的 inbox；
//! - `task_query`：按 actor/status/product 等过滤任务列表；
//! - `task_get`：按 task_id 取单任务。
//!
//! ## 错误模型
//!
//! - `SeqConflict`：HTTP 409，携带 `latest_task`（调用方据此重试带最新 seq）；
//! - `ApiError`：HTTP 非 2xx 非 409，携带状态码 + body；
//! - `Http`/`Json`/`Decode`：传输层 / 序列化层错误。
//!
//! ## 契约对齐
//!
//! 类型镜像自主仓 `产品线/AGENT FORGE/代码/services/agent-forge-api/src/lib.rs:578-828`
//! （V2Task / V2InboxItem / V2TaskEvent / V2ContentPointer / V2ExternalRef / V2TaskQuery）。
//! 本 crate 不直接 depend on agent-forge-api（A-1 vendoring 前先解耦·镜像类型对齐契约）。
//!
//! ## 不做
//!
//! - 不做重试/退避（调用方 ForgeScheduler 决策·A-3）；
//! - 不做缓存（inbox/task 实时拉·主动调度每 tick 拉新）；
//! - 不做鉴权（本机 127.0.0.1:18120 单 agent 独占·trust·与嵌入式 PG 同策略）。

use std::time::Duration;

use serde::{Deserialize, Serialize};

// ─── 契约镜像类型（对齐 agent-forge-api V2*） ───────────────────────────────────

/// V2 任务（对齐 V2Task@lib.rs:578）。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct V2Task {
    pub id: String,
    #[serde(default)]
    pub seq: u64,
    pub name: String,
    pub body: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient_actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub content: Option<V2ContentPointer>,
    pub attachments: Vec<V2TaskAttachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_refs: Vec<V2ExternalRef>,
    pub product: String,
    pub layer: String,
    pub platform: String,
    pub version: String,
    pub description: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct V2TaskAttachment {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<V2ContentPointer>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct V2ExternalRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub provider: String,
    pub resource_type: String,
    pub resource_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct V2ContentPointer {
    pub id: String,
    pub kind: String,
    pub mime_type: String,
    pub title: String,
    pub address: V2ContentAddress,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct V2ContentAddress {
    pub table: String,
    pub content_id: String,
    pub sha256: String,
    pub byte_size: u64,
}

/// V2 inbox 条目（对齐 V2InboxItem@lib.rs:664）。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct V2InboxItem {
    pub id: String,
    pub task: V2Task,
    pub reason: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient_actor: Option<String>,
}

/// V2 任务事件（对齐 V2TaskEvent@lib.rs:691）。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct V2TaskEvent {
    pub event_seq: u64,
    #[serde(default)]
    pub task_seq: u64,
    pub event_id: String,
    pub command_id: String,
    pub event_type: String,
    pub actor: String,
    pub task: V2Task,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<V2TaskSource>,
    #[serde(default)]
    pub needs_human_review: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct V2TaskSource {
    pub system: String,
    pub id: String,
}

/// task_command 成功响应（对齐 V2TaskCommandResponse@lib.rs:814）。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct V2TaskCommandResponse {
    pub task: V2Task,
    pub event: V2TaskEvent,
}

/// task_query 查询参数（对齐 V2TaskQuery@lib.rs:776）。
#[derive(Clone, Debug, Default, Serialize)]
pub struct V2TaskQuery {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient_actor: Option<String>,
}

/// task_query 响应（对齐 V2TaskQueryResponse@lib.rs:825）。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct V2TaskQueryResponse {
    pub items: Vec<V2TaskQueryItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct V2TaskQueryItem {
    pub task: V2Task,
}

/// inbox 响应（{ items: [...] }）。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct V2InboxResponse {
    pub items: Vec<V2InboxItem>,
}

// ─── 错误模型 ───────────────────────────────────────────────────────────────

/// 409 冲突响应体（对齐 ApiError.into_response 的 conflict 分支）。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct V2ConflictBody {
    pub status: String,
    pub error: String,
    pub latest_task: V2Task,
}

/// Forge V2 客户端错误。
#[derive(Debug, thiserror::Error)]
pub enum ForgeV2Error {
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("seq conflict for task {task_id}: expected {expected_seq}, got {provided_seq}")]
    SeqConflict {
        task_id: String,
        expected_seq: u64,
        provided_seq: u64,
        latest_task: V2Task,
    },
    #[error("api error: status={status} body={body}")]
    ApiError { status: u16, body: String },
    #[error("decode error: {0}")]
    Decode(String),
}

// ─── TaskCommand 枚举（7 类命令） ────────────────────────────────────────────

/// V2 任务命令（对齐 command_type 的 7 类：open/discuss/submit/accept/reject/assign/close）。
///
/// `Open` 不带 task_id/seq（服务端生成 TASK-* + seq=0）；
/// 其余 6 类必须带 task_id + 最新 seq（服务端校验·过期返 409）。
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TaskCommand {
    Open {
        command_id: String,
        actor: String,
        task: TaskInput,
    },
    Discuss {
        command_id: String,
        actor: String,
        task: TaskInput,
    },
    Submit {
        command_id: String,
        actor: String,
        task: TaskInput,
    },
    Accept {
        command_id: String,
        actor: String,
        task: TaskInput,
    },
    Reject {
        command_id: String,
        actor: String,
        task: TaskInput,
    },
    Assign {
        command_id: String,
        actor: String,
        task: TaskInput,
    },
    Close {
        command_id: String,
        actor: String,
        task: TaskInput,
    },
}

impl TaskCommand {
    /// 命令类型字符串（对齐 command_type）。
    pub fn command_type(&self) -> &'static str {
        match self {
            Self::Open { .. } => "open",
            Self::Discuss { .. } => "discuss",
            Self::Submit { .. } => "submit",
            Self::Accept { .. } => "accept",
            Self::Reject { .. } => "reject",
            Self::Assign { .. } => "assign",
            Self::Close { .. } => "close",
        }
    }

    /// 构造 Open 命令（不带 task_id/seq·服务端生成）。
    pub fn open(actor: &str, name: &str, body: &str, product: &str, layer: &str, platform: &str, version: &str, description: &str) -> Self {
        Self::Open {
            command_id: new_command_id(),
            actor: actor.to_string(),
            task: TaskInput {
                id: None,
                seq: None,
                name: Some(name.to_string()),
                body: Some(body.to_string()),
                status: None,
                recipient_actor: None,
                commit: None,
                content: None,
                attachments: Vec::new(),
                external_refs: None,
                product: Some(product.to_string()),
                layer: Some(layer.to_string()),
                platform: Some(platform.to_string()),
                version: Some(version.to_string()),
                description: Some(description.to_string()),
            },
        }
    }

    /// 构造 Discuss 命令（带 task_id + seq）。
    pub fn discuss(actor: &str, task_id: &str, seq: u64, body: &str) -> Self {
        Self::Discuss {
            command_id: new_command_id(),
            actor: actor.to_string(),
            task: TaskInput {
                id: Some(task_id.to_string()),
                seq: Some(seq),
                name: None,
                body: Some(body.to_string()),
                status: None,
                recipient_actor: None,
                commit: None,
                content: None,
                attachments: Vec::new(),
                external_refs: None,
                product: None,
                layer: None,
                platform: None,
                version: None,
                description: None,
            },
        }
    }

    /// 构造 Submit 命令（带 task_id + seq + 可选 commit）。
    pub fn submit(actor: &str, task_id: &str, seq: u64, body: &str, commit: Option<&str>) -> Self {
        Self::Submit {
            command_id: new_command_id(),
            actor: actor.to_string(),
            task: TaskInput {
                id: Some(task_id.to_string()),
                seq: Some(seq),
                name: None,
                body: Some(body.to_string()),
                status: None,
                recipient_actor: None,
                commit: commit.map(str::to_string),
                content: None,
                attachments: Vec::new(),
                external_refs: None,
                product: None,
                layer: None,
                platform: None,
                version: None,
                description: None,
            },
        }
    }

    /// 构造 Close 命令（带 task_id + seq）。
    pub fn close(actor: &str, task_id: &str, seq: u64, body: &str) -> Self {
        Self::Close {
            command_id: new_command_id(),
            actor: actor.to_string(),
            task: TaskInput {
                id: Some(task_id.to_string()),
                seq: Some(seq),
                name: None,
                body: Some(body.to_string()),
                status: None,
                recipient_actor: None,
                commit: None,
                content: None,
                attachments: Vec::new(),
                external_refs: None,
                product: None,
                layer: None,
                platform: None,
                version: None,
                description: None,
            },
        }
    }
}

/// 任务输入字段（对齐 V2TaskInput@lib.rs:723·所有字段可选·按命令类型填）。
#[derive(Clone, Debug, Serialize)]
pub struct TaskInput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient_actor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<V2ContentInput>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<V2AttachmentInput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_refs: Option<Vec<V2ExternalRef>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct V2ContentInput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub body: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum V2AttachmentInput {
    Name(String),
    Object {
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        content: Option<V2ContentInput>,
    },
}

fn new_command_id() -> String {
    format!("cmd-{}", uuid::Uuid::new_v4())
}

// ─── ForgeV2Client ──────────────────────────────────────────────────────────

/// Forge V2 HTTP 客户端。
pub struct ForgeV2Client {
    base_url: String,
    http: reqwest::Client,
    actor: String,
}

impl std::fmt::Debug for ForgeV2Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForgeV2Client")
            .field("base_url", &self.base_url)
            .field("actor", &self.actor)
            .finish()
    }
}

impl ForgeV2Client {
    /// 构造客户端。`base_url` 形如 `http://127.0.0.1:18120`（无尾斜杠）；`actor` = 本 daemon 的 principal_id。
    pub fn new(base_url: impl Into<String>, actor: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            actor: actor.into(),
        }
    }

    /// 本客户端的 actor 名（A-3 ForgeScheduler::with_client 复用客户端时取 actor 用）。
    pub fn actor(&self) -> &str {
        &self.actor
    }

    /// 健康检查（GET /health）。
    pub async fn health(&self) -> Result<serde_json::Value, ForgeV2Error> {
        let url = format!("{}/health", self.base_url);
        let resp = self.http.get(&url).send().await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(ForgeV2Error::ApiError {
                status: status.as_u16(),
                body,
            });
        }
        Ok(serde_json::from_str(&body)?)
    }

    /// 发送任务命令（POST /api/v2/tasks/commands）。
    ///
    /// 成功返 `V2TaskCommandResponse`（含 task + event）；
    /// seq 过期返 `ForgeV2Error::SeqConflict`（携带 latest_task·调用方重试用新 seq）。
    pub async fn task_command(&self, cmd: TaskCommand) -> Result<V2TaskCommandResponse, ForgeV2Error> {
        let url = format!("{}/api/v2/tasks/commands", self.base_url);
        let resp = self.http.post(&url).json(&cmd).send().await?;
        let status = resp.status();
        let body = resp.text().await?;
        if status.is_success() {
            return Ok(serde_json::from_str(&body).map_err(|e| ForgeV2Error::Decode(format!("{e}: body={body}")))?);
        }
        if status.as_u16() == 409 {
            // 解析 conflict body：{ status, error, latest_task }
            let conflict: V2ConflictBody = serde_json::from_str(&body).map_err(|e| {
                ForgeV2Error::Decode(format!("conflict body decode failed: {e}: body={body}"))
            })?;
            // 从 latest_task 提取 task_id + seq（=expected）+ 从 cmd 提取 provided_seq
            let (task_id, provided_seq) = self.extract_task_id_and_seq(&cmd);
            return Err(ForgeV2Error::SeqConflict {
                task_id,
                expected_seq: conflict.latest_task.seq,
                provided_seq,
                latest_task: conflict.latest_task,
            });
        }
        Err(ForgeV2Error::ApiError {
            status: status.as_u16(),
            body,
        })
    }

    /// 拉取本 actor 的 inbox（GET /api/v2/inbox?actor=...）。
    pub async fn inbox_list(&self) -> Result<Vec<V2InboxItem>, ForgeV2Error> {
        self.inbox_list_for(&self.actor).await
    }

    /// 拉取指定 actor 的 inbox。
    pub async fn inbox_list_for(&self, actor: &str) -> Result<Vec<V2InboxItem>, ForgeV2Error> {
        let url = format!("{}/api/v2/inbox", self.base_url);
        let resp = self.http.get(&url).query(&[("actor", actor)]).send().await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(ForgeV2Error::ApiError {
                status: status.as_u16(),
                body,
            });
        }
        let parsed: V2InboxResponse = serde_json::from_str(&body).map_err(|e| {
            ForgeV2Error::Decode(format!("inbox decode failed: {e}: body={body}"))
        })?;
        Ok(parsed.items)
    }

    /// 查询任务列表（GET /api/v2/tasks?...）。
    pub async fn task_query(&self, q: &V2TaskQuery) -> Result<V2TaskQueryResponse, ForgeV2Error> {
        let url = format!("{}/api/v2/tasks", self.base_url);
        let resp = self.http.get(&url).query(q).send().await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(ForgeV2Error::ApiError {
                status: status.as_u16(),
                body,
            });
        }
        Ok(serde_json::from_str(&body).map_err(|e| {
            ForgeV2Error::Decode(format!("task_query decode failed: {e}: body={body}"))
        })?)
    }

    /// 按 task_id 取单任务（GET /api/v2/tasks/{task_id}）。
    pub async fn task_get(&self, task_id: &str) -> Result<V2Task, ForgeV2Error> {
        let url = format!("{}/api/v2/tasks/{}", self.base_url, task_id);
        let resp = self.http.get(&url).send().await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(ForgeV2Error::ApiError {
                status: status.as_u16(),
                body,
            });
        }
        Ok(serde_json::from_str(&body).map_err(|e| {
            ForgeV2Error::Decode(format!("task_get decode failed: {e}: body={body}"))
        })?)
    }

    /// 从 cmd 提取 task_id + provided_seq（用于 SeqConflict 错误构造）。
    fn extract_task_id_and_seq(&self, cmd: &TaskCommand) -> (String, u64) {
        let task = match cmd {
            TaskCommand::Open { task, .. } => task,
            TaskCommand::Discuss { task, .. } => task,
            TaskCommand::Submit { task, .. } => task,
            TaskCommand::Accept { task, .. } => task,
            TaskCommand::Reject { task, .. } => task,
            TaskCommand::Assign { task, .. } => task,
            TaskCommand::Close { task, .. } => task,
        };
        (
            task.id.clone().unwrap_or_default(),
            task.seq.unwrap_or(0),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn sample_task(id: &str, seq: u64) -> V2Task {
        V2Task {
            id: id.to_string(),
            seq,
            name: "test-task".to_string(),
            body: "test body".to_string(),
            status: "open".to_string(),
            recipient_actor: None,
            commit: None,
            content: None,
            attachments: Vec::new(),
            external_refs: Vec::new(),
            product: "agentos-x".to_string(),
            layer: "daemon".to_string(),
            platform: "linux".to_string(),
            version: "1.0.0".to_string(),
            description: "test".to_string(),
        }
    }

    #[tokio::test]
    async fn health_ok() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/health"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "status": "ok", "service": "agent-forge-api", "mode": "m0", "persistence_mode": "memory"
            })))
            .mount(&server)
            .await;
        let client = ForgeV2Client::new(server.uri(), "actor-1");
        let h = client.health().await.unwrap();
        assert_eq!(h["status"], "ok");
    }

    #[tokio::test]
    async fn task_command_open_returns_response() {
        let server = MockServer::start().await;
        let task = sample_task("TASK-001", 0);
        let event = V2TaskEvent {
            event_seq: 1,
            task_seq: 0,
            event_id: "evt-1".to_string(),
            command_id: "cmd-1".to_string(),
            event_type: "TaskOpened".to_string(),
            actor: "actor-1".to_string(),
            task: task.clone(),
            source: None,
            needs_human_review: false,
            created_at: chrono::Utc::now(),
        };
        let resp_body = serde_json::json!({ "task": task, "event": event });
        Mock::given(method("POST"))
            .and(path("/api/v2/tasks/commands"))
            .respond_with(ResponseTemplate::new(200).set_body_json(resp_body))
            .mount(&server)
            .await;
        let client = ForgeV2Client::new(server.uri(), "actor-1");
        let cmd = TaskCommand::open("actor-1", "test", "body", "agentos-x", "daemon", "linux", "1.0.0", "desc");
        let resp = client.task_command(cmd).await.unwrap();
        assert_eq!(resp.task.id, "TASK-001");
        assert_eq!(resp.event.event_type, "TaskOpened");
    }

    #[tokio::test]
    async fn task_command_seq_conflict_returns_latest_task() {
        let server = MockServer::start().await;
        let latest = sample_task("TASK-001", 5); // 服务端最新 seq=5
        let conflict_body = serde_json::json!({
            "status": "conflict",
            "error": "task.seq conflict for TASK-001: expected 5, got 3",
            "latest_task": latest
        });
        Mock::given(method("POST"))
            .and(path("/api/v2/tasks/commands"))
            .respond_with(ResponseTemplate::new(409).set_body_json(conflict_body))
            .mount(&server)
            .await;
        let client = ForgeV2Client::new(server.uri(), "actor-1");
        let cmd = TaskCommand::discuss("actor-1", "TASK-001", 3, "discuss body"); // 客户端用 seq=3
        let err = client.task_command(cmd).await.unwrap_err();
        match err {
            ForgeV2Error::SeqConflict { task_id, expected_seq, provided_seq, latest_task } => {
                assert_eq!(task_id, "TASK-001");
                assert_eq!(expected_seq, 5);
                assert_eq!(provided_seq, 3);
                assert_eq!(latest_task.seq, 5);
            }
            other => panic!("expected SeqConflict, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn task_command_api_error_on_400() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v2/tasks/commands"))
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
                "status": "failed", "error": "invalid command"
            })))
            .mount(&server)
            .await;
        let client = ForgeV2Client::new(server.uri(), "actor-1");
        let cmd = TaskCommand::open("actor-1", "test", "body", "agentos-x", "daemon", "linux", "1.0.0", "desc");
        let err = client.task_command(cmd).await.unwrap_err();
        match err {
            ForgeV2Error::ApiError { status, body } => {
                assert_eq!(status, 400);
                assert!(body.contains("invalid command"));
            }
            other => panic!("expected ApiError, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn inbox_list_returns_items() {
        let server = MockServer::start().await;
        let task = sample_task("TASK-001", 0);
        let item = V2InboxItem {
            id: "inbox-1".to_string(),
            task: task.clone(),
            reason: "task_command".to_string(),
            state: "action_requested".to_string(),
            sender_actor: Some("daemon-1".to_string()),
            recipient_actor: Some("actor-1".to_string()),
        };
        Mock::given(method("GET"))
            .and(path("/api/v2/inbox"))
            .and(query_param("actor", "actor-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "items": [item] })))
            .mount(&server)
            .await;
        let client = ForgeV2Client::new(server.uri(), "actor-1");
        let items = client.inbox_list().await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].task.id, "TASK-001");
    }

    #[tokio::test]
    async fn task_query_returns_items() {
        let server = MockServer::start().await;
        let task = sample_task("TASK-001", 0);
        Mock::given(method("GET"))
            .and(path("/api/v2/tasks"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "items": [{ "task": task }],
                "next_cursor": null
            })))
            .mount(&server)
            .await;
        let client = ForgeV2Client::new(server.uri(), "actor-1");
        let q = V2TaskQuery { actor: Some("actor-1".to_string()), ..Default::default() };
        let resp = client.task_query(&q).await.unwrap();
        assert_eq!(resp.items.len(), 1);
        assert_eq!(resp.items[0].task.id, "TASK-001");
    }

    #[tokio::test]
    async fn task_get_returns_single_task() {
        let server = MockServer::start().await;
        let task = sample_task("TASK-001", 0);
        Mock::given(method("GET"))
            .and(path("/api/v2/tasks/TASK-001"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::to_value(&task).unwrap()))
            .mount(&server)
            .await;
        let client = ForgeV2Client::new(server.uri(), "actor-1");
        let t = client.task_get("TASK-001").await.unwrap();
        assert_eq!(t.id, "TASK-001");
    }

    #[test]
    fn task_command_constructors_set_correct_type() {
        let open = TaskCommand::open("a", "n", "b", "p", "l", "pl", "v", "d");
        assert_eq!(open.command_type(), "open");
        let discuss = TaskCommand::discuss("a", "TASK-1", 0, "b");
        assert_eq!(discuss.command_type(), "discuss");
        let submit = TaskCommand::submit("a", "TASK-1", 0, "b", Some("abc123"));
        assert_eq!(submit.command_type(), "submit");
        let close = TaskCommand::close("a", "TASK-1", 0, "b");
        assert_eq!(close.command_type(), "close");
    }
}
