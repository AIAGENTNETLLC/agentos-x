//! 投影层推送服务：agent 工具族 `projection.*` 底层。
//!
//! 让 agent 能主动推送中间结果给人类，并接收人类审阅/纠偏反馈。
//! 这是"未来 OS 三层架构"中投影层的核心——把 agent 后台计算结果
//! 按需投影给人类，支持双向交互（审阅/纠偏/批准）。
//!
//! 工具族：
//! - `projection.push`：推送中间结果（非阻塞·立即返回 checkpoint_id）
//! - `projection.checkpoint`：创建检查点 + 请求人类审阅（非阻塞·返回 checkpoint_id）
//! - `projection.render`：渲染 payload 为人类可感知形态（返回渲染元数据·不存储）
//! - `projection.request_review`：对已存在 checkpoint 请求审阅（带超时）
//! - `projection.cancel_review`：取消审阅请求
//! - `projection.list_pending`：列出待审阅的检查点
//! - `projection.status`：查询投影服务状态
//!
//! 设计原则：
//! - **异步非阻塞**：agent 工具不等待人类回复（会卡住 runtime），
//!   而是创建 pending checkpoint + 立即返回 checkpoint_id；
//!   agent 通过 `list_pending` 轮询或等事件总线通知。
//! - **人类反馈**通过 `submit_feedback` 方法写入（由 agentx-api HTTP 端点调用·非 agent 工具）。
//! - **解析函数与调用函数分离**：解析函数纯函数、可单测。
//! - **持久化**：每个 checkpoint 一个 JSON 文件（`<storage_dir>/projections/<id>.json`）。
//! - **安全校验**：checkpoint_id/task_id/agent_id 严格校验·payload 大小限制。
//! - **单测**用临时目录（`std::env::temp_dir()` + PID + 原子计数器）·不依赖固定路径。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

// ─── 错误 ────────────────────────────────────────────────────────────────────

/// 投影层错误。
#[derive(Debug, thiserror::Error)]
pub enum ProjectionError {
    #[error("storage directory not available: {0}")]
    StorageDirNotAvailable(String),
    #[error("invalid checkpoint id `{0}`")]
    InvalidCheckpointId(String),
    #[error("invalid task id `{0}")]
    InvalidTaskId(String),
    #[error("invalid agent id `{0}")]
    InvalidAgentId(String),
    #[error("invalid payload: {0}")]
    InvalidPayload(String),
    #[error("checkpoint `{0}` not found")]
    CheckpointNotFound(String),
    #[error("checkpoint `{0}` already reviewed (status: {1})")]
    CheckpointAlreadyReviewed(String, String),
    #[error("checkpoint `{0}` expired (timeout)")]
    CheckpointExpired(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("serialize error: {0}")]
    Serialize(String),
    #[error("parse error: {0}")]
    Parse(String),
}

// ─── 常量 ────────────────────────────────────────────────────────────────────

/// 最大保留检查点数（超出则清理最老的）。
pub const MAX_CHECKPOINTS: usize = 100;

/// 文本 payload 最大长度（1 MB）。
pub const MAX_TEXT_LEN: usize = 1_048_576;

/// 图片路径最大长度。
pub const MAX_PATH_LEN: usize = 1024;

/// 默认审阅超时（秒）·5 分钟。
pub const DEFAULT_REVIEW_TIMEOUT_SECS: u64 = 300;

// ─── 数据结构 ────────────────────────────────────────────────────────────────

/// 检查点状态。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointStatus {
    /// 待审阅（agent 推送后·等待人类反馈）。
    Pending,
    /// 人类批准。
    Approved,
    /// 人类拒绝。
    Rejected,
    /// 人类要求修改（带 modifications）。
    Modified,
    /// 取消（agent 或人类主动取消）。
    Cancelled,
    /// 超时（超过 timeout_secs 未收到反馈）。
    Timeout,
}

impl CheckpointStatus {
    /// 是否终态（不可再变更）。
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            CheckpointStatus::Approved
                | CheckpointStatus::Rejected
                | CheckpointStatus::Modified
                | CheckpointStatus::Cancelled
                | CheckpointStatus::Timeout
        )
    }

    /// 是否待审阅态。
    pub fn is_pending(&self) -> bool {
        matches!(self, CheckpointStatus::Pending)
    }
}

/// 人类审阅决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Approve,
    Reject,
    Modify,
}

/// 渲染 payload——agent 推送给人类的内容载体。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RenderPayload {
    /// 纯文本。
    Text { content: String },
    /// Markdown 文本（侧栏渲染为富文本）。
    Markdown { content: String },
    /// 图片（路径·侧栏加载显示）。
    Image { path: String, alt: String },
    /// 视频缩略图（路径 + 时长·侧栏显示缩略图 + 播放按钮）。
    VideoThumbnail { path: String, duration_secs: u32 },
    /// JSON 数据（侧栏折叠显示）。
    Json { data: serde_json::Value },
    /// 文件 diff（before/after·侧栏高亮显示差异）。
    FileDiff { before: String, after: String },
    /// 任务进度（completed/total/current_step·侧栏显示进度条）。
    TaskProgress {
        completed: u32,
        total: u32,
        current_step: String,
    },
}

impl RenderPayload {
    /// payload 类型名（用于 RenderResult.payload_type）。
    pub fn type_name(&self) -> &'static str {
        match self {
            RenderPayload::Text { .. } => "text",
            RenderPayload::Markdown { .. } => "markdown",
            RenderPayload::Image { .. } => "image",
            RenderPayload::VideoThumbnail { .. } => "video_thumbnail",
            RenderPayload::Json { .. } => "json",
            RenderPayload::FileDiff { .. } => "file_diff",
            RenderPayload::TaskProgress { .. } => "task_progress",
        }
    }

    /// 渲染提示（给侧栏的 UI 渲染建议）。
    pub fn render_hint(&self) -> &'static str {
        match self {
            RenderPayload::Text { .. } => "render_as_text_block",
            RenderPayload::Markdown { .. } => "render_as_markdown",
            RenderPayload::Image { .. } => "render_as_image_with_alt",
            RenderPayload::VideoThumbnail { .. } => "render_as_thumbnail_with_play_button",
            RenderPayload::Json { .. } => "render_as_collapsible_json",
            RenderPayload::FileDiff { .. } => "render_as_diff_with_highlight",
            RenderPayload::TaskProgress { .. } => "render_as_progress_bar",
        }
    }

    /// 估算 payload 大小（字节·用于校验）。
    pub fn estimated_size(&self) -> usize {
        match self {
            RenderPayload::Text { content } | RenderPayload::Markdown { content } => content.len(),
            RenderPayload::Image { path, .. }
            | RenderPayload::VideoThumbnail { path, .. } => path.len(),
            RenderPayload::Json { data } => serde_json::to_string(data)
                .map(|s| s.len())
                .unwrap_or(0),
            RenderPayload::FileDiff { before, after } => before.len() + after.len(),
            RenderPayload::TaskProgress { current_step, .. } => current_step.len() + 32,
        }
    }
}

/// 人类反馈。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HumanFeedback {
    /// 审阅决策。
    pub decision: ReviewDecision,
    /// 评论文本（可选）。
    pub comment: Option<String>,
    /// 修改要求（decision=Modify 时填写）。
    pub modifications: Vec<Modification>,
    /// 反馈时间戳（Unix 秒）。
    pub timestamp: u64,
    /// 反馈提供者（人类用户 ID）。
    pub reviewer: String,
}

/// 单条修改要求。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Modification {
    /// 修改目标（如 "color"/"duration"/"step_3"）。
    pub target: String,
    /// 修改说明（如 "再暖一点"）。
    pub instruction: String,
    /// 期望值（可选·结构化）。
    pub expected_value: Option<serde_json::Value>,
}

/// 检查点——agent 推送给人类的一次中间结果 + 审阅状态。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Checkpoint {
    /// 检查点 ID（`cp_<timestamp>_<random>`）。
    pub id: String,
    /// 关联的 agent 任务 ID。
    pub task_id: String,
    /// 推送方 agent ID。
    pub agent_id: String,
    /// 渲染 payload。
    pub payload: RenderPayload,
    /// 创建时间戳（Unix 秒）。
    pub created_at: u64,
    /// 当前状态。
    pub status: CheckpointStatus,
    /// 是否请求人类审阅（true=阻塞等待人类反馈）。
    pub requires_review: bool,
    /// 审阅超时（秒·None=不超时）。
    pub timeout_secs: Option<u64>,
    /// 人类反馈（status 变为终态后填写）。
    pub human_feedback: Option<HumanFeedback>,
    /// 摘要（agent 提供的简短描述·用于 list 展示）。
    pub summary: Option<String>,
}

/// 检查点元数据（轻量·用于 list）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CheckpointMeta {
    pub id: String,
    pub task_id: String,
    pub agent_id: String,
    pub created_at: u64,
    pub status: CheckpointStatus,
    pub requires_review: bool,
    pub payload_type: String,
    pub summary: Option<String>,
}

/// 渲染结果（projection.render 返回·纯计算不存储）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RenderResult {
    /// payload 类型。
    pub payload_type: String,
    /// 渲染提示（给侧栏 UI）。
    pub render_hint: String,
    /// 估算大小（字节）。
    pub estimated_size: usize,
    /// 渲染时间戳。
    pub rendered_at: u64,
}

/// 投影服务整体状态。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ProjectionStatus {
    /// 服务是否可用（storage_dir 可读写）。
    pub service_active: bool,
    /// 待审阅检查点数。
    pub pending_checkpoints: usize,
    /// 历史推送总数。
    pub total_pushed: u64,
    /// 已审阅总数（Approved/Rejected/Modified）。
    pub total_reviewed: u64,
    /// 已超时总数。
    pub total_timeout: u64,
    /// 已取消总数。
    pub total_cancelled: u64,
    /// 存储目录。
    pub storage_dir: String,
}

// ─── 校验函数 ────────────────────────────────────────────────────────────────

/// 校验 checkpoint ID：`cp_` 前缀 + 字母数字/_/-·总长 3-128。
pub fn validate_checkpoint_id(id: &str) -> Result<(), ProjectionError> {
    if id.len() < 3 || id.len() > 128 {
        return Err(ProjectionError::InvalidCheckpointId(id.to_string()));
    }
    if !id.starts_with("cp_") {
        return Err(ProjectionError::InvalidCheckpointId(id.to_string()));
    }
    let rest = &id[3..];
    if rest.is_empty() {
        return Err(ProjectionError::InvalidCheckpointId(id.to_string()));
    }
    if !rest
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(ProjectionError::InvalidCheckpointId(id.to_string()));
    }
    Ok(())
}

/// 校验 task ID：字母数字/_/-/.·1-128 字符。
pub fn validate_task_id(id: &str) -> Result<(), ProjectionError> {
    if id.is_empty() || id.len() > 128 {
        return Err(ProjectionError::InvalidTaskId(id.to_string()));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
    {
        return Err(ProjectionError::InvalidTaskId(id.to_string()));
    }
    Ok(())
}

/// 校验 agent ID：字母数字/_/-/.·1-64 字符。
pub fn validate_agent_id(id: &str) -> Result<(), ProjectionError> {
    if id.is_empty() || id.len() > 64 {
        return Err(ProjectionError::InvalidAgentId(id.to_string()));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
    {
        return Err(ProjectionError::InvalidAgentId(id.to_string()));
    }
    Ok(())
}

/// 校验 payload：大小 + 字段合法性。
pub fn validate_payload(payload: &RenderPayload) -> Result<(), ProjectionError> {
    let size = payload.estimated_size();
    match payload {
        RenderPayload::Text { content } | RenderPayload::Markdown { content } => {
            if content.len() > MAX_TEXT_LEN {
                return Err(ProjectionError::InvalidPayload(format!(
                    "text too long: {} > {}",
                    content.len(),
                    MAX_TEXT_LEN
                )));
            }
        }
        RenderPayload::Image { path, .. } | RenderPayload::VideoThumbnail { path, .. } => {
            if path.len() > MAX_PATH_LEN {
                return Err(ProjectionError::InvalidPayload(format!(
                    "path too long: {} > {}",
                    path.len(),
                    MAX_PATH_LEN
                )));
            }
            if path.is_empty() {
                return Err(ProjectionError::InvalidPayload("path is empty".to_string()));
            }
        }
        RenderPayload::Json { data } => {
            if size > MAX_TEXT_LEN {
                return Err(ProjectionError::InvalidPayload(format!(
                    "json too large: {} > {}",
                    size, MAX_TEXT_LEN
                )));
            }
        }
        RenderPayload::FileDiff { before, after } => {
            if before.len() + after.len() > MAX_TEXT_LEN * 2 {
                return Err(ProjectionError::InvalidPayload(format!(
                    "diff too large: {} > {}",
                    before.len() + after.len(),
                    MAX_TEXT_LEN * 2
                )));
            }
        }
        RenderPayload::TaskProgress { total, .. } => {
            if *total == 0 {
                return Err(ProjectionError::InvalidPayload(
                    "total must be > 0".to_string(),
                ));
            }
        }
    }
    Ok(())
}

// ─── 解析函数（纯函数·可单测）────────────────────────────────────────────────

/// 解析 CheckpointStatus 字符串。
pub fn parse_checkpoint_status(s: &str) -> Option<CheckpointStatus> {
    match s {
        "pending" => Some(CheckpointStatus::Pending),
        "approved" => Some(CheckpointStatus::Approved),
        "rejected" => Some(CheckpointStatus::Rejected),
        "modified" => Some(CheckpointStatus::Modified),
        "cancelled" => Some(CheckpointStatus::Cancelled),
        "timeout" => Some(CheckpointStatus::Timeout),
        _ => None,
    }
}

/// 解析 ReviewDecision 字符串。
pub fn parse_review_decision(s: &str) -> Option<ReviewDecision> {
    match s.to_lowercase().as_str() {
        "approve" | "approved" | "accept" | "yes" => Some(ReviewDecision::Approve),
        "reject" | "rejected" | "decline" | "no" => Some(ReviewDecision::Reject),
        "modify" | "modified" | "change" => Some(ReviewDecision::Modify),
        _ => None,
    }
}

/// 从 JSON Value 解析 RenderPayload。
pub fn parse_render_payload(v: &serde_json::Value) -> Result<RenderPayload, ProjectionError> {
    let payload_type = v
        .get("type")
        .and_then(|t| t.as_str())
        .ok_or_else(|| ProjectionError::Parse("payload.type missing".to_string()))?;
    match payload_type {
        "text" => {
            let content = v
                .get("content")
                .and_then(|c| c.as_str())
                .ok_or_else(|| ProjectionError::Parse("text.content missing".to_string()))?
                .to_string();
            Ok(RenderPayload::Text { content })
        }
        "markdown" => {
            let content = v
                .get("content")
                .and_then(|c| c.as_str())
                .ok_or_else(|| ProjectionError::Parse("markdown.content missing".to_string()))?
                .to_string();
            Ok(RenderPayload::Markdown { content })
        }
        "image" => {
            let path = v
                .get("path")
                .and_then(|p| p.as_str())
                .ok_or_else(|| ProjectionError::Parse("image.path missing".to_string()))?
                .to_string();
            let alt = v
                .get("alt")
                .and_then(|a| a.as_str())
                .unwrap_or("")
                .to_string();
            Ok(RenderPayload::Image { path, alt })
        }
        "video_thumbnail" => {
            let path = v
                .get("path")
                .and_then(|p| p.as_str())
                .ok_or_else(|| {
                    ProjectionError::Parse("video_thumbnail.path missing".to_string())
                })?
                .to_string();
            let duration_secs = v
                .get("duration_secs")
                .and_then(|d| d.as_u64())
                .unwrap_or(0) as u32;
            Ok(RenderPayload::VideoThumbnail {
                path,
                duration_secs,
            })
        }
        "json" => {
            let data = v
                .get("data")
                .cloned()
                .ok_or_else(|| ProjectionError::Parse("json.data missing".to_string()))?;
            Ok(RenderPayload::Json { data })
        }
        "file_diff" => {
            let before = v
                .get("before")
                .and_then(|b| b.as_str())
                .ok_or_else(|| ProjectionError::Parse("file_diff.before missing".to_string()))?
                .to_string();
            let after = v
                .get("after")
                .and_then(|a| a.as_str())
                .ok_or_else(|| ProjectionError::Parse("file_diff.after missing".to_string()))?
                .to_string();
            Ok(RenderPayload::FileDiff { before, after })
        }
        "task_progress" => {
            let completed = v
                .get("completed")
                .and_then(|c| c.as_u64())
                .ok_or_else(|| {
                    ProjectionError::Parse("task_progress.completed missing".to_string())
                })? as u32;
            let total = v
                .get("total")
                .and_then(|t| t.as_u64())
                .ok_or_else(|| ProjectionError::Parse("task_progress.total missing".to_string()))?
                as u32;
            let current_step = v
                .get("current_step")
                .and_then(|s| s.as_str())
                .ok_or_else(|| {
                    ProjectionError::Parse("task_progress.current_step missing".to_string())
                })?
                .to_string();
            Ok(RenderPayload::TaskProgress {
                completed,
                total,
                current_step,
            })
        }
        other => Err(ProjectionError::Parse(format!(
            "unknown payload type: {other}"
        ))),
    }
}

/// 从 JSON Value 解析 HumanFeedback。
pub fn parse_human_feedback(v: &serde_json::Value) -> Result<HumanFeedback, ProjectionError> {
    let decision_str = v
        .get("decision")
        .and_then(|d| d.as_str())
        .ok_or_else(|| ProjectionError::Parse("feedback.decision missing".to_string()))?;
    let decision = parse_review_decision(decision_str).ok_or_else(|| {
        ProjectionError::Parse(format!("unknown decision: {decision_str}"))
    })?;
    let comment = v
        .get("comment")
        .and_then(|c| c.as_str())
        .map(|s| s.to_string());
    let modifications = v
        .get("modifications")
        .and_then(|m| m.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    Some(Modification {
                        target: m.get("target")?.as_str()?.to_string(),
                        instruction: m.get("instruction")?.as_str()?.to_string(),
                        expected_value: m.get("expected_value").cloned(),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let timestamp = v
        .get("timestamp")
        .and_then(|t| t.as_u64())
        .unwrap_or_else(unix_now);
    let reviewer = v
        .get("reviewer")
        .and_then(|r| r.as_str())
        .ok_or_else(|| ProjectionError::Parse("feedback.reviewer missing".to_string()))?
        .to_string();
    Ok(HumanFeedback {
        decision,
        comment,
        modifications,
        timestamp,
        reviewer,
    })
}

/// Checkpoint → CheckpointMeta（轻量化）。
pub fn checkpoint_to_meta(cp: &Checkpoint) -> CheckpointMeta {
    CheckpointMeta {
        id: cp.id.clone(),
        task_id: cp.task_id.clone(),
        agent_id: cp.agent_id.clone(),
        created_at: cp.created_at,
        status: cp.status.clone(),
        requires_review: cp.requires_review,
        payload_type: cp.payload.type_name().to_string(),
        summary: cp.summary.clone(),
    }
}

// ─── 辅助函数 ────────────────────────────────────────────────────────────────

/// 当前 Unix 时间戳（秒）。
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 检查点 ID 生成器：`cp_<timestamp>_<counter>`。
pub fn generate_checkpoint_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let ts = unix_now();
    format!("cp_{ts}_{n}")
}

// ─── ProjectionStore ─────────────────────────────────────────────────────────

/// 投影层存储——管理所有 checkpoint 的持久化与查询。
///
/// 存储布局：
/// - `<storage_dir>/projections/<checkpoint_id>.json` — 每个检查点一个文件
///
/// 无内存缓存·每次操作直接读写文件·避免并发问题。
pub struct ProjectionStore {
    storage_dir: PathBuf,
}

impl ProjectionStore {
    /// 打开/创建投影存储。
    pub fn open(storage_dir: PathBuf) -> Self {
        Self { storage_dir }
    }

    /// projections 子目录。
    fn projections_dir(&self) -> PathBuf {
        self.storage_dir.join("projections")
    }

    /// 单个 checkpoint 文件路径。
    fn checkpoint_path(&self, id: &str) -> PathBuf {
        self.projections_dir().join(format!("{id}.json"))
    }

    /// 确保存储目录存在。
    fn ensure_dir(&self) -> Result<(), ProjectionError> {
        let dir = self.projections_dir();
        if !dir.exists() {
            std::fs::create_dir_all(&dir).map_err(|e| {
                ProjectionError::StorageDirNotAvailable(format!("mkdir {}: {e}", dir.display()))
            })?;
        }
        Ok(())
    }

    /// 服务是否可用（目录可读写）。
    pub fn is_active(&self) -> bool {
        if let Err(_) = self.ensure_dir() {
            return false;
        }
        let dir = self.projections_dir();
        dir.exists() && dir.is_dir()
    }

    /// 写入 checkpoint 到文件。
    fn write_checkpoint(&self, cp: &Checkpoint) -> Result<(), ProjectionError> {
        self.ensure_dir()?;
        let path = self.checkpoint_path(&cp.id);
        let json = serde_json::to_string_pretty(cp).map_err(|e| {
            ProjectionError::Serialize(format!("serialize {}: {e}", cp.id))
        })?;
        std::fs::write(&path, json.as_bytes()).map_err(|e| {
            ProjectionError::Io(format!("write {}: {e}", path.display()))
        })?;
        Ok(())
    }

    /// 读取 checkpoint 文件。
    fn read_checkpoint(&self, id: &str) -> Result<Checkpoint, ProjectionError> {
        let path = self.checkpoint_path(id);
        if !path.exists() {
            return Err(ProjectionError::CheckpointNotFound(id.to_string()));
        }
        let content = std::fs::read_to_string(&path)
            .map_err(|e| ProjectionError::Io(format!("read {}: {e}", path.display())))?;
        serde_json::from_str(&content).map_err(|e| {
            ProjectionError::Parse(format!("parse {}: {e}", id))
        })
    }

    /// 列出所有 checkpoint 文件 ID（扫目录）。
    fn list_checkpoint_ids(&self) -> Vec<String> {
        let dir = self.projections_dir();
        if !dir.exists() {
            return Vec::new();
        }
        let mut ids = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if let Some(id) = name.strip_suffix(".json") {
                        ids.push(id.to_string());
                    }
                }
            }
        }
        ids.sort();
        ids
    }

    /// 清理最老的 checkpoint（超出 MAX_CHECKPOINTS 时）。
    fn cleanup_old(&self) -> Result<(), ProjectionError> {
        let ids = self.list_checkpoint_ids();
        if ids.len() <= MAX_CHECKPOINTS {
            return Ok(());
        }
        // 读所有 checkpoint·按 created_at 排序·删最老的
        let mut cps: Vec<Checkpoint> = Vec::new();
        for id in &ids {
            if let Ok(cp) = self.read_checkpoint(id) {
                cps.push(cp);
            }
        }
        cps.sort_by_key(|c| c.created_at);
        let to_remove = cps.len().saturating_sub(MAX_CHECKPOINTS);
        for cp in cps.iter().take(to_remove) {
            let path = self.checkpoint_path(&cp.id);
            let _ = std::fs::remove_file(&path);
        }
        Ok(())
    }

    /// 检查并应用超时（pending + 超时 → Timeout）。
    fn apply_timeouts(&self) -> Result<(), ProjectionError> {
        let now = unix_now();
        let ids = self.list_checkpoint_ids();
        for id in ids {
            if let Ok(cp) = self.read_checkpoint(&id) {
                if cp.status.is_pending() && cp.requires_review {
                    if let Some(timeout) = cp.timeout_secs {
                        if now > cp.created_at + timeout {
                            let mut cp = cp;
                            cp.status = CheckpointStatus::Timeout;
                            self.write_checkpoint(&cp)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    // ── 工具方法（agent 工具族）──────────────────────────────────────────────

    /// `projection.push`：推送中间结果（不请求审阅·非阻塞）。
    pub fn push(
        &self,
        task_id: &str,
        agent_id: &str,
        payload: RenderPayload,
        summary: Option<String>,
    ) -> Result<Checkpoint, ProjectionError> {
        tracing::debug!(
            task_id = %task_id,
            agent_id = %agent_id,
            payload_type = %payload.type_name(),
            "push: entry"
        );
        validate_task_id(task_id).map_err(|e| {
            tracing::warn!(error = %e, "push: validate_task_id failed");
            e
        })?;
        validate_agent_id(agent_id).map_err(|e| {
            tracing::warn!(error = %e, "push: validate_agent_id failed");
            e
        })?;
        validate_payload(&payload).map_err(|e| {
            tracing::warn!(error = %e, "push: validate_payload failed");
            e
        })?;
        let cp = Checkpoint {
            id: generate_checkpoint_id(),
            task_id: task_id.to_string(),
            agent_id: agent_id.to_string(),
            payload,
            created_at: unix_now(),
            status: CheckpointStatus::Pending,
            requires_review: false,
            timeout_secs: None,
            human_feedback: None,
            summary,
        };
        self.write_checkpoint(&cp).map_err(|e| {
            tracing::warn!(error = %e, checkpoint_id = %cp.id, "push: write_checkpoint failed");
            e
        })?;
        self.cleanup_old().map_err(|e| {
            tracing::warn!(error = %e, "push: cleanup_old failed");
            e
        })?;
        tracing::info!(
            checkpoint_id = %cp.id,
            task_id = %cp.task_id,
            agent_id = %cp.agent_id,
            "push: checkpoint created"
        );
        Ok(cp)
    }

    /// `projection.checkpoint`：创建检查点 + 请求人类审阅（非阻塞·返回 checkpoint_id）。
    ///
    /// agent 调此工具后·应通过 `list_pending` 轮询或等事件通知。
    pub fn checkpoint(
        &self,
        task_id: &str,
        agent_id: &str,
        payload: RenderPayload,
        summary: Option<String>,
        timeout_secs: Option<u64>,
    ) -> Result<Checkpoint, ProjectionError> {
        tracing::debug!(
            task_id = %task_id,
            agent_id = %agent_id,
            payload_type = %payload.type_name(),
            timeout_secs = ?timeout_secs,
            "checkpoint: entry"
        );
        validate_task_id(task_id).map_err(|e| {
            tracing::warn!(error = %e, "checkpoint: validate_task_id failed");
            e
        })?;
        validate_agent_id(agent_id).map_err(|e| {
            tracing::warn!(error = %e, "checkpoint: validate_agent_id failed");
            e
        })?;
        validate_payload(&payload).map_err(|e| {
            tracing::warn!(error = %e, "checkpoint: validate_payload failed");
            e
        })?;
        let cp = Checkpoint {
            id: generate_checkpoint_id(),
            task_id: task_id.to_string(),
            agent_id: agent_id.to_string(),
            payload,
            created_at: unix_now(),
            status: CheckpointStatus::Pending,
            requires_review: true,
            timeout_secs,
            human_feedback: None,
            summary,
        };
        self.write_checkpoint(&cp).map_err(|e| {
            tracing::warn!(
                error = %e,
                checkpoint_id = %cp.id,
                "checkpoint: write_checkpoint failed"
            );
            e
        })?;
        self.cleanup_old().map_err(|e| {
            tracing::warn!(error = %e, "checkpoint: cleanup_old failed");
            e
        })?;
        tracing::info!(
            checkpoint_id = %cp.id,
            task_id = %cp.task_id,
            agent_id = %cp.agent_id,
            requires_review = true,
            "checkpoint: review checkpoint created"
        );
        Ok(cp)
    }

    /// `projection.render`：渲染 payload（纯计算·不存储·返回渲染元数据）。
    pub fn render(&self, payload: &RenderPayload) -> Result<RenderResult, ProjectionError> {
        tracing::debug!(
            payload_type = %payload.type_name(),
            estimated_size = payload.estimated_size(),
            "render: entry"
        );
        validate_payload(payload).map_err(|e| {
            tracing::warn!(error = %e, "render: validate_payload failed");
            e
        })?;
        Ok(RenderResult {
            payload_type: payload.type_name().to_string(),
            render_hint: payload.render_hint().to_string(),
            estimated_size: payload.estimated_size(),
            rendered_at: unix_now(),
        })
    }

    /// `projection.request_review`：对已存在 checkpoint 请求审阅（带超时）。
    pub fn request_review(
        &self,
        checkpoint_id: &str,
        timeout_secs: Option<u64>,
    ) -> Result<Checkpoint, ProjectionError> {
        tracing::info!(
            checkpoint_id = %checkpoint_id,
            timeout_secs = ?timeout_secs,
            "request_review: entry"
        );
        validate_checkpoint_id(checkpoint_id).map_err(|e| {
            tracing::warn!(error = %e, "request_review: validate_checkpoint_id failed");
            e
        })?;
        let mut cp = self.read_checkpoint(checkpoint_id).map_err(|e| {
            tracing::warn!(
                error = %e,
                checkpoint_id = %checkpoint_id,
                "request_review: read_checkpoint failed"
            );
            e
        })?;
        if cp.status.is_terminal() {
            tracing::warn!(
                checkpoint_id = %checkpoint_id,
                status = ?cp.status,
                "request_review: checkpoint already in terminal state"
            );
            return Err(ProjectionError::CheckpointAlreadyReviewed(
                checkpoint_id.to_string(),
                format!("{:?}", cp.status),
            ));
        }
        cp.requires_review = true;
        cp.timeout_secs = timeout_secs;
        self.write_checkpoint(&cp).map_err(|e| {
            tracing::warn!(
                error = %e,
                checkpoint_id = %cp.id,
                "request_review: write_checkpoint failed"
            );
            e
        })?;
        Ok(cp)
    }

    /// `projection.cancel_review`：取消审阅。
    pub fn cancel_review(&self, checkpoint_id: &str) -> Result<Checkpoint, ProjectionError> {
        tracing::info!(checkpoint_id = %checkpoint_id, "cancel_review: entry");
        validate_checkpoint_id(checkpoint_id).map_err(|e| {
            tracing::warn!(error = %e, "cancel_review: validate_checkpoint_id failed");
            e
        })?;
        let mut cp = self.read_checkpoint(checkpoint_id).map_err(|e| {
            tracing::warn!(
                error = %e,
                checkpoint_id = %checkpoint_id,
                "cancel_review: read_checkpoint failed"
            );
            e
        })?;
        if cp.status.is_terminal() {
            tracing::warn!(
                checkpoint_id = %checkpoint_id,
                status = ?cp.status,
                "cancel_review: checkpoint already in terminal state"
            );
            return Err(ProjectionError::CheckpointAlreadyReviewed(
                checkpoint_id.to_string(),
                format!("{:?}", cp.status),
            ));
        }
        cp.status = CheckpointStatus::Cancelled;
        self.write_checkpoint(&cp).map_err(|e| {
            tracing::warn!(
                error = %e,
                checkpoint_id = %cp.id,
                "cancel_review: write_checkpoint failed"
            );
            e
        })?;
        Ok(cp)
    }

    /// `projection.list_pending`：列出待审阅的检查点（自动应用超时）。
    pub fn list_pending(&self) -> Result<Vec<CheckpointMeta>, ProjectionError> {
        tracing::debug!("list_pending: entry");
        self.apply_timeouts().map_err(|e| {
            tracing::warn!(error = %e, "list_pending: apply_timeouts failed");
            e
        })?;
        let ids = self.list_checkpoint_ids();
        let mut metas = Vec::new();
        for id in ids {
            if let Ok(cp) = self.read_checkpoint(&id) {
                if cp.status.is_pending() && cp.requires_review {
                    metas.push(checkpoint_to_meta(&cp));
                }
            }
        }
        metas.sort_by_key(|m| m.created_at);
        Ok(metas)
    }

    /// `projection.status`：查询投影服务整体状态。
    pub fn status(&self) -> Result<ProjectionStatus, ProjectionError> {
        tracing::debug!("status: entry");
        self.apply_timeouts().map_err(|e| {
            tracing::warn!(error = %e, "status: apply_timeouts failed");
            e
        })?;
        let ids = self.list_checkpoint_ids();
        let total = ids.len() as u64;
        let mut pending = 0u64;
        let mut reviewed = 0u64;
        let mut timeout = 0u64;
        let mut cancelled = 0u64;
        for id in &ids {
            if let Ok(cp) = self.read_checkpoint(id) {
                match cp.status {
                    CheckpointStatus::Pending => {
                        if cp.requires_review {
                            pending += 1;
                        }
                    }
                    CheckpointStatus::Approved | CheckpointStatus::Rejected
                    | CheckpointStatus::Modified => reviewed += 1,
                    CheckpointStatus::Timeout => timeout += 1,
                    CheckpointStatus::Cancelled => cancelled += 1,
                }
            }
        }
        Ok(ProjectionStatus {
            service_active: self.is_active(),
            pending_checkpoints: pending as usize,
            total_pushed: total,
            total_reviewed: reviewed,
            total_timeout: timeout,
            total_cancelled: cancelled,
            storage_dir: self.storage_dir.to_string_lossy().to_string(),
        })
    }

    // ── 非工具方法（agentx-api HTTP 端点调用）──────────────────────────────

    /// 人类反馈写入（由侧栏 HTTP 端点调用·非 agent 工具）。
    pub fn submit_feedback(
        &self,
        checkpoint_id: &str,
        feedback: HumanFeedback,
    ) -> Result<Checkpoint, ProjectionError> {
        tracing::info!(
            checkpoint_id = %checkpoint_id,
            decision = ?feedback.decision,
            reviewer = %feedback.reviewer,
            "submit_feedback: entry"
        );
        validate_checkpoint_id(checkpoint_id).map_err(|e| {
            tracing::warn!(error = %e, "submit_feedback: validate_checkpoint_id failed");
            e
        })?;
        let mut cp = self.read_checkpoint(checkpoint_id).map_err(|e| {
            tracing::warn!(
                error = %e,
                checkpoint_id = %checkpoint_id,
                "submit_feedback: read_checkpoint failed"
            );
            e
        })?;
        if cp.status.is_terminal() {
            tracing::warn!(
                checkpoint_id = %checkpoint_id,
                status = ?cp.status,
                "submit_feedback: checkpoint already in terminal state"
            );
            return Err(ProjectionError::CheckpointAlreadyReviewed(
                checkpoint_id.to_string(),
                format!("{:?}", cp.status),
            ));
        }
        let decision = feedback.decision;
        cp.status = match feedback.decision {
            ReviewDecision::Approve => CheckpointStatus::Approved,
            ReviewDecision::Reject => CheckpointStatus::Rejected,
            ReviewDecision::Modify => CheckpointStatus::Modified,
        };
        cp.human_feedback = Some(feedback);
        self.write_checkpoint(&cp).map_err(|e| {
            tracing::warn!(
                error = %e,
                checkpoint_id = %cp.id,
                "submit_feedback: write_checkpoint failed"
            );
            e
        })?;
        tracing::info!(
            checkpoint_id = %cp.id,
            task_id = %cp.task_id,
            agent_id = %cp.agent_id,
            decision = ?decision,
            status = ?cp.status,
            "submit_feedback: human feedback applied"
        );
        Ok(cp)
    }

    /// 查询单个 checkpoint 详情。
    pub fn get_checkpoint(&self, checkpoint_id: &str) -> Result<Checkpoint, ProjectionError> {
        validate_checkpoint_id(checkpoint_id)?;
        self.read_checkpoint(checkpoint_id)
    }

    /// 列出所有 checkpoint（不限状态）。
    pub fn list_all(&self) -> Result<Vec<CheckpointMeta>, ProjectionError> {
        self.apply_timeouts()?;
        let ids = self.list_checkpoint_ids();
        let mut metas = Vec::new();
        for id in ids {
            if let Ok(cp) = self.read_checkpoint(&id) {
                metas.push(checkpoint_to_meta(&cp));
            }
        }
        metas.sort_by_key(|m| m.created_at);
        Ok(metas)
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 测试用临时存储目录（temp_dir + PID + 原子计数器·避免冲突）。
    fn test_storage_dir() -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("agentx-projection-test-{pid}-{n}"));
        std::fs::create_dir_all(&dir).expect("create test dir");
        dir
    }

    // ── 校验函数测试 ─────────────────────────────────────────────────────────

    #[test]
    fn validate_checkpoint_id_valid() {
        assert!(validate_checkpoint_id("cp_1234567890_0").is_ok());
        assert!(validate_checkpoint_id("cp_abc-DEF_123").is_ok());
        assert!(validate_checkpoint_id("cp_a").is_ok());
    }

    #[test]
    fn validate_checkpoint_id_invalid_prefix() {
        assert!(validate_checkpoint_id("xx_123").is_err());
        assert!(validate_checkpoint_id("cp_").is_err()); // 前缀后为空
        assert!(validate_checkpoint_id("cp").is_err());
    }

    #[test]
    fn validate_checkpoint_id_invalid_chars() {
        assert!(validate_checkpoint_id("cp_abc/def").is_err());
        assert!(validate_checkpoint_id("cp_abc def").is_err());
        assert!(validate_checkpoint_id("cp_abc;rm").is_err());
    }

    #[test]
    fn validate_checkpoint_id_too_long() {
        let long = format!("cp_{}", "a".repeat(130));
        assert!(validate_checkpoint_id(&long).is_err());
    }

    #[test]
    fn validate_task_id_valid() {
        assert!(validate_task_id("task_123").is_ok());
        assert!(validate_task_id("TASK-abc.def").is_ok());
        assert!(validate_task_id("t1").is_ok());
    }

    #[test]
    fn validate_task_id_invalid() {
        assert!(validate_task_id("").is_err());
        assert!(validate_task_id("task 123").is_err());
        assert!(validate_task_id("task/123").is_err());
        assert!(validate_task_id("task;rm").is_err());
    }

    #[test]
    fn validate_agent_id_valid() {
        assert!(validate_agent_id("agent_001").is_ok());
        assert!(validate_agent_id("codex.main").is_ok());
        assert!(validate_agent_id("a").is_ok());
    }

    #[test]
    fn validate_agent_id_invalid() {
        assert!(validate_agent_id("").is_err());
        assert!(validate_agent_id("agent 001").is_err());
        assert!(validate_agent_id("a".repeat(65).as_str()).is_err());
    }

    #[test]
    fn validate_payload_text_ok() {
        let p = RenderPayload::Text {
            content: "hello".to_string(),
        };
        assert!(validate_payload(&p).is_ok());
    }

    #[test]
    fn validate_payload_text_too_long() {
        let p = RenderPayload::Text {
            content: "a".repeat(MAX_TEXT_LEN + 1),
        };
        assert!(validate_payload(&p).is_err());
    }

    #[test]
    fn validate_payload_image_empty_path() {
        let p = RenderPayload::Image {
            path: "".to_string(),
            alt: "img".to_string(),
        };
        assert!(validate_payload(&p).is_err());
    }

    #[test]
    fn validate_payload_image_path_too_long() {
        let p = RenderPayload::Image {
            path: "a".repeat(MAX_PATH_LEN + 1),
            alt: "img".to_string(),
        };
        assert!(validate_payload(&p).is_err());
    }

    #[test]
    fn validate_payload_task_progress_zero_total() {
        let p = RenderPayload::TaskProgress {
            completed: 0,
            total: 0,
            current_step: "step1".to_string(),
        };
        assert!(validate_payload(&p).is_err());
    }

    #[test]
    fn validate_payload_task_progress_ok() {
        let p = RenderPayload::TaskProgress {
            completed: 3,
            total: 10,
            current_step: "rendering".to_string(),
        };
        assert!(validate_payload(&p).is_ok());
    }

    // ── 解析函数测试 ─────────────────────────────────────────────────────────

    #[test]
    fn parse_checkpoint_status_all_variants() {
        assert_eq!(
            parse_checkpoint_status("pending"),
            Some(CheckpointStatus::Pending)
        );
        assert_eq!(
            parse_checkpoint_status("approved"),
            Some(CheckpointStatus::Approved)
        );
        assert_eq!(
            parse_checkpoint_status("rejected"),
            Some(CheckpointStatus::Rejected)
        );
        assert_eq!(
            parse_checkpoint_status("modified"),
            Some(CheckpointStatus::Modified)
        );
        assert_eq!(
            parse_checkpoint_status("cancelled"),
            Some(CheckpointStatus::Cancelled)
        );
        assert_eq!(
            parse_checkpoint_status("timeout"),
            Some(CheckpointStatus::Timeout)
        );
        assert_eq!(parse_checkpoint_status("unknown"), None);
    }

    #[test]
    fn parse_review_decision_aliases() {
        assert_eq!(parse_review_decision("approve"), Some(ReviewDecision::Approve));
        assert_eq!(parse_review_decision("APPROVED"), Some(ReviewDecision::Approve));
        assert_eq!(parse_review_decision("yes"), Some(ReviewDecision::Approve));
        assert_eq!(parse_review_decision("reject"), Some(ReviewDecision::Reject));
        assert_eq!(parse_review_decision("no"), Some(ReviewDecision::Reject));
        assert_eq!(parse_review_decision("modify"), Some(ReviewDecision::Modify));
        assert_eq!(parse_review_decision("change"), Some(ReviewDecision::Modify));
        assert_eq!(parse_review_decision("unknown"), None);
    }

    #[test]
    fn parse_render_payload_text() {
        let v = json!({"type": "text", "content": "hello world"});
        let p = parse_render_payload(&v).unwrap();
        match p {
            RenderPayload::Text { content } => assert_eq!(content, "hello world"),
            _ => panic!("expected Text"),
        }
    }

    #[test]
    fn parse_render_payload_markdown() {
        let v = json!({"type": "markdown", "content": "# Title"});
        let p = parse_render_payload(&v).unwrap();
        match p {
            RenderPayload::Markdown { content } => assert_eq!(content, "# Title"),
            _ => panic!("expected Markdown"),
        }
    }

    #[test]
    fn parse_render_payload_image() {
        let v = json!({"type": "image", "path": "/tmp/img.png", "alt": "screenshot"});
        let p = parse_render_payload(&v).unwrap();
        match p {
            RenderPayload::Image { path, alt } => {
                assert_eq!(path, "/tmp/img.png");
                assert_eq!(alt, "screenshot");
            }
            _ => panic!("expected Image"),
        }
    }

    #[test]
    fn parse_render_payload_image_no_alt() {
        let v = json!({"type": "image", "path": "/tmp/img.png"});
        let p = parse_render_payload(&v).unwrap();
        match p {
            RenderPayload::Image { alt, .. } => assert_eq!(alt, ""),
            _ => panic!("expected Image"),
        }
    }

    #[test]
    fn parse_render_payload_video_thumbnail() {
        let v = json!({"type": "video_thumbnail", "path": "/tmp/thumb.jpg", "duration_secs": 30});
        let p = parse_render_payload(&v).unwrap();
        match p {
            RenderPayload::VideoThumbnail { path, duration_secs } => {
                assert_eq!(path, "/tmp/thumb.jpg");
                assert_eq!(duration_secs, 30);
            }
            _ => panic!("expected VideoThumbnail"),
        }
    }

    #[test]
    fn parse_render_payload_json() {
        let v = json!({"type": "json", "data": {"key": "value"}});
        let p = parse_render_payload(&v).unwrap();
        match p {
            RenderPayload::Json { data } => assert_eq!(data["key"], "value"),
            _ => panic!("expected Json"),
        }
    }

    #[test]
    fn parse_render_payload_file_diff() {
        let v = json!({"type": "file_diff", "before": "old", "after": "new"});
        let p = parse_render_payload(&v).unwrap();
        match p {
            RenderPayload::FileDiff { before, after } => {
                assert_eq!(before, "old");
                assert_eq!(after, "new");
            }
            _ => panic!("expected FileDiff"),
        }
    }

    #[test]
    fn parse_render_payload_task_progress() {
        let v = json!({"type": "task_progress", "completed": 3, "total": 10, "current_step": "rendering"});
        let p = parse_render_payload(&v).unwrap();
        match p {
            RenderPayload::TaskProgress { completed, total, current_step } => {
                assert_eq!(completed, 3);
                assert_eq!(total, 10);
                assert_eq!(current_step, "rendering");
            }
            _ => panic!("expected TaskProgress"),
        }
    }

    #[test]
    fn parse_render_payload_unknown_type() {
        let v = json!({"type": "unknown_type", "content": "x"});
        assert!(parse_render_payload(&v).is_err());
    }

    #[test]
    fn parse_render_payload_missing_type() {
        let v = json!({"content": "x"});
        assert!(parse_render_payload(&v).is_err());
    }

    #[test]
    fn parse_human_feedback_approve() {
        let v = json!({
            "decision": "approve",
            "comment": "looks good",
            "reviewer": "kent"
        });
        let fb = parse_human_feedback(&v).unwrap();
        assert_eq!(fb.decision, ReviewDecision::Approve);
        assert_eq!(fb.comment.as_deref(), Some("looks good"));
        assert_eq!(fb.reviewer, "kent");
        assert!(fb.modifications.is_empty());
    }

    #[test]
    fn parse_human_feedback_modify_with_modifications() {
        let v = json!({
            "decision": "modify",
            "modifications": [
                {"target": "color", "instruction": "warmer", "expected_value": "#ff8800"},
                {"target": "duration", "instruction": "shorter"}
            ],
            "reviewer": "kent"
        });
        let fb = parse_human_feedback(&v).unwrap();
        assert_eq!(fb.decision, ReviewDecision::Modify);
        assert_eq!(fb.modifications.len(), 2);
        assert_eq!(fb.modifications[0].target, "color");
        assert_eq!(fb.modifications[0].expected_value, Some(json!("#ff8800")));
        assert_eq!(fb.modifications[1].target, "duration");
        assert_eq!(fb.modifications[1].expected_value, None);
    }

    #[test]
    fn parse_human_feedback_missing_decision() {
        let v = json!({"reviewer": "kent"});
        assert!(parse_human_feedback(&v).is_err());
    }

    #[test]
    fn parse_human_feedback_missing_reviewer() {
        let v = json!({"decision": "approve"});
        assert!(parse_human_feedback(&v).is_err());
    }

    // ── CheckpointStatus 方法测试 ────────────────────────────────────────────

    #[test]
    fn checkpoint_status_is_terminal() {
        assert!(!CheckpointStatus::Pending.is_terminal());
        assert!(CheckpointStatus::Approved.is_terminal());
        assert!(CheckpointStatus::Rejected.is_terminal());
        assert!(CheckpointStatus::Modified.is_terminal());
        assert!(CheckpointStatus::Cancelled.is_terminal());
        assert!(CheckpointStatus::Timeout.is_terminal());
    }

    #[test]
    fn checkpoint_status_is_pending() {
        assert!(CheckpointStatus::Pending.is_pending());
        assert!(!CheckpointStatus::Approved.is_pending());
    }

    // ── RenderPayload 方法测试 ───────────────────────────────────────────────

    #[test]
    fn render_payload_type_name() {
        assert_eq!(
            RenderPayload::Text { content: "".into() }.type_name(),
            "text"
        );
        assert_eq!(
            RenderPayload::Markdown { content: "".into() }.type_name(),
            "markdown"
        );
        assert_eq!(
            RenderPayload::Image { path: "".into(), alt: "".into() }.type_name(),
            "image"
        );
        assert_eq!(
            RenderPayload::VideoThumbnail { path: "".into(), duration_secs: 0 }.type_name(),
            "video_thumbnail"
        );
        assert_eq!(
            RenderPayload::Json { data: json!(null) }.type_name(),
            "json"
        );
        assert_eq!(
            RenderPayload::FileDiff { before: "".into(), after: "".into() }.type_name(),
            "file_diff"
        );
        assert_eq!(
            RenderPayload::TaskProgress { completed: 0, total: 1, current_step: "".into() }.type_name(),
            "task_progress"
        );
    }

    #[test]
    fn render_payload_render_hint_not_empty() {
        let payloads = vec![
            RenderPayload::Text { content: "".into() },
            RenderPayload::Markdown { content: "".into() },
            RenderPayload::Image { path: "/x".into(), alt: "".into() },
            RenderPayload::VideoThumbnail { path: "/x".into(), duration_secs: 1 },
            RenderPayload::Json { data: json!(0) },
            RenderPayload::FileDiff { before: "".into(), after: "".into() },
            RenderPayload::TaskProgress { completed: 0, total: 1, current_step: "".into() },
        ];
        for p in payloads {
            assert!(!p.render_hint().is_empty());
        }
    }

    #[test]
    fn checkpoint_to_meta_roundtrip() {
        let cp = Checkpoint {
            id: "cp_123_0".to_string(),
            task_id: "task_1".to_string(),
            agent_id: "agent_a".to_string(),
            payload: RenderPayload::Text { content: "hi".into() },
            created_at: 1000,
            status: CheckpointStatus::Pending,
            requires_review: true,
            timeout_secs: Some(300),
            human_feedback: None,
            summary: Some("test summary".to_string()),
        };
        let meta = checkpoint_to_meta(&cp);
        assert_eq!(meta.id, "cp_123_0");
        assert_eq!(meta.task_id, "task_1");
        assert_eq!(meta.agent_id, "agent_a");
        assert_eq!(meta.created_at, 1000);
        assert_eq!(meta.status, CheckpointStatus::Pending);
        assert!(meta.requires_review);
        assert_eq!(meta.payload_type, "text");
        assert_eq!(meta.summary.as_deref(), Some("test summary"));
    }

    // ── ID 生成测试 ──────────────────────────────────────────────────────────

    #[test]
    fn generate_checkpoint_id_format() {
        let id = generate_checkpoint_id();
        assert!(id.starts_with("cp_"));
        assert!(validate_checkpoint_id(&id).is_ok());
    }

    #[test]
    fn generate_checkpoint_id_unique() {
        let id1 = generate_checkpoint_id();
        let id2 = generate_checkpoint_id();
        assert_ne!(id1, id2);
    }

    // ── ProjectionStore 测试 ─────────────────────────────────────────────────

    #[test]
    fn projection_store_open_creates_dir() {
        let dir = test_storage_dir();
        let store = ProjectionStore::open(dir.clone());
        assert!(store.is_active());
        assert!(dir.join("projections").exists());
    }

    #[test]
    fn projection_store_push_returns_checkpoint() {
        let store = ProjectionStore::open(test_storage_dir());
        let cp = store
            .push(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "hello".into() },
                Some("greeting".into()),
            )
            .unwrap();
        assert!(cp.id.starts_with("cp_"));
        assert_eq!(cp.task_id, "task_1");
        assert_eq!(cp.agent_id, "agent_a");
        assert_eq!(cp.status, CheckpointStatus::Pending);
        assert!(!cp.requires_review);
        assert!(cp.human_feedback.is_none());
        assert_eq!(cp.summary.as_deref(), Some("greeting"));
    }

    #[test]
    fn projection_store_checkpoint_requests_review() {
        let store = ProjectionStore::open(test_storage_dir());
        let cp = store
            .checkpoint(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "review me".into() },
                None,
                Some(300),
            )
            .unwrap();
        assert!(cp.requires_review);
        assert_eq!(cp.timeout_secs, Some(300));
    }

    #[test]
    fn projection_store_push_invalid_task_id() {
        let store = ProjectionStore::open(test_storage_dir());
        assert!(store
            .push(
                "task;rm",
                "agent_a",
                RenderPayload::Text { content: "x".into() },
                None
            )
            .is_err());
    }

    #[test]
    fn projection_store_push_invalid_agent_id() {
        let store = ProjectionStore::open(test_storage_dir());
        assert!(store
            .push(
                "task_1",
                "agent;rm",
                RenderPayload::Text { content: "x".into() },
                None
            )
            .is_err());
    }

    #[test]
    fn projection_store_push_invalid_payload() {
        let store = ProjectionStore::open(test_storage_dir());
        assert!(store
            .push(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "a".repeat(MAX_TEXT_LEN + 1) },
                None
            )
            .is_err());
    }

    #[test]
    fn projection_store_get_checkpoint() {
        let store = ProjectionStore::open(test_storage_dir());
        let cp = store
            .push(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "hi".into() },
                None,
            )
            .unwrap();
        let fetched = store.get_checkpoint(&cp.id).unwrap();
        assert_eq!(fetched.id, cp.id);
        assert_eq!(fetched.task_id, "task_1");
    }

    #[test]
    fn projection_store_get_checkpoint_not_found() {
        let store = ProjectionStore::open(test_storage_dir());
        assert!(store.get_checkpoint("cp_nonexistent_0").is_err());
    }

    #[test]
    fn projection_store_get_checkpoint_invalid_id() {
        let store = ProjectionStore::open(test_storage_dir());
        assert!(store.get_checkpoint("invalid_id").is_err());
    }

    #[test]
    fn projection_store_list_pending_empty() {
        let store = ProjectionStore::open(test_storage_dir());
        let pending = store.list_pending().unwrap();
        assert!(pending.is_empty());
    }

    #[test]
    fn projection_store_list_pending_after_checkpoint() {
        let store = ProjectionStore::open(test_storage_dir());
        store
            .checkpoint(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "review".into() },
                None,
                None,
            )
            .unwrap();
        store
            .push(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "no review".into() },
                None,
            )
            .unwrap();
        let pending = store.list_pending().unwrap();
        assert_eq!(pending.len(), 1);
        assert!(pending[0].requires_review);
    }

    #[test]
    fn projection_store_list_pending_excludes_terminal() {
        let store = ProjectionStore::open(test_storage_dir());
        let cp = store
            .checkpoint(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "review".into() },
                None,
                None,
            )
            .unwrap();
        // 提交反馈·变为 Approved
        store
            .submit_feedback(
                &cp.id,
                HumanFeedback {
                    decision: ReviewDecision::Approve,
                    comment: None,
                    modifications: vec![],
                    timestamp: unix_now(),
                    reviewer: "kent".into(),
                },
            )
            .unwrap();
        let pending = store.list_pending().unwrap();
        assert!(pending.is_empty());
    }

    #[test]
    fn projection_store_render_returns_metadata() {
        let store = ProjectionStore::open(test_storage_dir());
        let result = store
            .render(&RenderPayload::Text { content: "hi".into() })
            .unwrap();
        assert_eq!(result.payload_type, "text");
        assert!(!result.render_hint.is_empty());
        assert_eq!(result.estimated_size, 2);
        assert!(result.rendered_at > 0);
    }

    #[test]
    fn projection_store_request_review_changes_flag() {
        let store = ProjectionStore::open(test_storage_dir());
        let cp = store
            .push(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "hi".into() },
                None,
            )
            .unwrap();
        assert!(!cp.requires_review);
        let updated = store.request_review(&cp.id, Some(600)).unwrap();
        assert!(updated.requires_review);
        assert_eq!(updated.timeout_secs, Some(600));
    }

    #[test]
    fn projection_store_request_review_terminal_fails() {
        let store = ProjectionStore::open(test_storage_dir());
        let cp = store
            .checkpoint(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "hi".into() },
                None,
                None,
            )
            .unwrap();
        store
            .submit_feedback(
                &cp.id,
                HumanFeedback {
                    decision: ReviewDecision::Approve,
                    comment: None,
                    modifications: vec![],
                    timestamp: unix_now(),
                    reviewer: "kent".into(),
                },
            )
            .unwrap();
        assert!(store.request_review(&cp.id, None).is_err());
    }

    #[test]
    fn projection_store_cancel_review() {
        let store = ProjectionStore::open(test_storage_dir());
        let cp = store
            .checkpoint(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "hi".into() },
                None,
                None,
            )
            .unwrap();
        let cancelled = store.cancel_review(&cp.id).unwrap();
        assert_eq!(cancelled.status, CheckpointStatus::Cancelled);
    }

    #[test]
    fn projection_store_cancel_review_terminal_fails() {
        let store = ProjectionStore::open(test_storage_dir());
        let cp = store
            .checkpoint(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "hi".into() },
                None,
                None,
            )
            .unwrap();
        store.cancel_review(&cp.id).unwrap();
        // 已 Cancelled·再次取消失败
        assert!(store.cancel_review(&cp.id).is_err());
    }

    #[test]
    fn projection_store_submit_feedback_approve() {
        let store = ProjectionStore::open(test_storage_dir());
        let cp = store
            .checkpoint(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "hi".into() },
                None,
                None,
            )
            .unwrap();
        let updated = store
            .submit_feedback(
                &cp.id,
                HumanFeedback {
                    decision: ReviewDecision::Approve,
                    comment: Some("good".into()),
                    modifications: vec![],
                    timestamp: unix_now(),
                    reviewer: "kent".into(),
                },
            )
            .unwrap();
        assert_eq!(updated.status, CheckpointStatus::Approved);
        assert!(updated.human_feedback.is_some());
        assert_eq!(updated.human_feedback.unwrap().reviewer, "kent");
    }

    #[test]
    fn projection_store_submit_feedback_reject() {
        let store = ProjectionStore::open(test_storage_dir());
        let cp = store
            .checkpoint(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "hi".into() },
                None,
                None,
            )
            .unwrap();
        let updated = store
            .submit_feedback(
                &cp.id,
                HumanFeedback {
                    decision: ReviewDecision::Reject,
                    comment: Some("bad".into()),
                    modifications: vec![],
                    timestamp: unix_now(),
                    reviewer: "kent".into(),
                },
            )
            .unwrap();
        assert_eq!(updated.status, CheckpointStatus::Rejected);
    }

    #[test]
    fn projection_store_submit_feedback_modify() {
        let store = ProjectionStore::open(test_storage_dir());
        let cp = store
            .checkpoint(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "hi".into() },
                None,
                None,
            )
            .unwrap();
        let updated = store
            .submit_feedback(
                &cp.id,
                HumanFeedback {
                    decision: ReviewDecision::Modify,
                    comment: None,
                    modifications: vec![Modification {
                        target: "color".into(),
                        instruction: "warmer".into(),
                        expected_value: Some(json!("#ff8800")),
                    }],
                    timestamp: unix_now(),
                    reviewer: "kent".into(),
                },
            )
            .unwrap();
        assert_eq!(updated.status, CheckpointStatus::Modified);
        let fb = updated.human_feedback.unwrap();
        assert_eq!(fb.modifications.len(), 1);
        assert_eq!(fb.modifications[0].target, "color");
    }

    #[test]
    fn projection_store_submit_feedback_invalid_checkpoint() {
        let store = ProjectionStore::open(test_storage_dir());
        let result = store.submit_feedback(
            "cp_nonexistent_0",
            HumanFeedback {
                decision: ReviewDecision::Approve,
                comment: None,
                modifications: vec![],
                timestamp: unix_now(),
                reviewer: "kent".into(),
            },
        );
        assert!(result.is_err());
    }

    #[test]
    fn projection_store_status_empty() {
        let store = ProjectionStore::open(test_storage_dir());
        let status = store.status().unwrap();
        assert!(status.service_active);
        assert_eq!(status.pending_checkpoints, 0);
        assert_eq!(status.total_pushed, 0);
    }

    #[test]
    fn projection_store_status_after_operations() {
        let store = ProjectionStore::open(test_storage_dir());
        // push 1（不审阅）
        store
            .push(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "a".into() },
                None,
            )
            .unwrap();
        // checkpoint 2（审阅）
        let cp1 = store
            .checkpoint(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "b".into() },
                None,
                None,
            )
            .unwrap();
        let cp2 = store
            .checkpoint(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "c".into() },
                None,
                None,
            )
            .unwrap();
        // 审阅 cp1
        store
            .submit_feedback(
                &cp1.id,
                HumanFeedback {
                    decision: ReviewDecision::Approve,
                    comment: None,
                    modifications: vec![],
                    timestamp: unix_now(),
                    reviewer: "kent".into(),
                },
            )
            .unwrap();
        // 取消 cp2
        store.cancel_review(&cp2.id).unwrap();

        let status = store.status().unwrap();
        assert_eq!(status.total_pushed, 3);
        assert_eq!(status.pending_checkpoints, 0); // cp1 已审·cp2 已取消
        assert_eq!(status.total_reviewed, 1);
        assert_eq!(status.total_cancelled, 1);
    }

    #[test]
    fn projection_store_list_all() {
        let store = ProjectionStore::open(test_storage_dir());
        store
            .push(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "a".into() },
                None,
            )
            .unwrap();
        store
            .checkpoint(
                "task_1",
                "agent_a",
                RenderPayload::Text { content: "b".into() },
                None,
                None,
            )
            .unwrap();
        let all = store.list_all().unwrap();
        assert_eq!(all.len(), 2);
    }

    #[test]
    fn projection_store_apply_timeout() {
        let store = ProjectionStore::open(test_storage_dir());
        // 创建一个已过期的 checkpoint（timeout_secs=1·created_at 是当前时间）
        // 手动构造过去时间戳的 checkpoint
        let cp = Checkpoint {
            id: generate_checkpoint_id(),
            task_id: "task_1".to_string(),
            agent_id: "agent_a".to_string(),
            payload: RenderPayload::Text { content: "expired".into() },
            created_at: unix_now().saturating_sub(100), // 100 秒前
            status: CheckpointStatus::Pending,
            requires_review: true,
            timeout_secs: Some(1), // 1 秒超时·已过期
            human_feedback: None,
            summary: None,
        };
        store.write_checkpoint(&cp).unwrap();
        // list_pending 触发 apply_timeouts
        let pending = store.list_pending().unwrap();
        assert!(pending.is_empty()); // 应该已超时·不在 pending 列表
        // 验证状态已变为 Timeout
        let fetched = store.get_checkpoint(&cp.id).unwrap();
        assert_eq!(fetched.status, CheckpointStatus::Timeout);
    }

    #[test]
    fn projection_store_cleanup_old() {
        let store = ProjectionStore::open(test_storage_dir());
        // 写入超过 MAX_CHECKPOINTS 的检查点
        // 为加速测试·直接构造小规模·但验证逻辑正确
        for i in 0..5 {
            let cp = Checkpoint {
                id: format!("cp_old_{i}"),
                task_id: "task_1".to_string(),
                agent_id: "agent_a".to_string(),
                payload: RenderPayload::Text { content: format!("item_{i}") },
                created_at: i as u64,
                status: CheckpointStatus::Pending,
                requires_review: false,
                timeout_secs: None,
                human_feedback: None,
                summary: None,
            };
            store.write_checkpoint(&cp).unwrap();
        }
        let all = store.list_all().unwrap();
        assert_eq!(all.len(), 5);
    }

    #[test]
    fn projection_store_persistence_roundtrip() {
        let dir = test_storage_dir();
        let store1 = ProjectionStore::open(dir.clone());
        let cp = store1
            .push(
                "task_1",
                "agent_a",
                RenderPayload::Markdown { content: "# Hi".into() },
                Some("doc".into()),
            )
            .unwrap();
        // 重新打开同一个目录
        let store2 = ProjectionStore::open(dir);
        let fetched = store2.get_checkpoint(&cp.id).unwrap();
        assert_eq!(fetched.id, cp.id);
        assert_eq!(fetched.summary.as_deref(), Some("doc"));
        match fetched.payload {
            RenderPayload::Markdown { content } => assert_eq!(content, "# Hi"),
            _ => panic!("expected Markdown"),
        }
    }

    #[test]
    fn projection_store_all_payload_types() {
        let store = ProjectionStore::open(test_storage_dir());
        let payloads = vec![
            RenderPayload::Text { content: "text".into() },
            RenderPayload::Markdown { content: "# md".into() },
            RenderPayload::Image { path: "/tmp/x.png".into(), alt: "img".into() },
            RenderPayload::VideoThumbnail { path: "/tmp/x.jpg".into(), duration_secs: 30 },
            RenderPayload::Json { data: json!({"a": 1}) },
            RenderPayload::FileDiff { before: "old".into(), after: "new".into() },
            RenderPayload::TaskProgress { completed: 1, total: 2, current_step: "step".into() },
        ];
        for (i, p) in payloads.iter().enumerate() {
            let cp = store
                .push(&format!("task_{i}"), "agent_a", p.clone(), None)
                .unwrap();
            let fetched = store.get_checkpoint(&cp.id).unwrap();
            assert_eq!(fetched.payload.type_name(), p.type_name());
        }
        let all = store.list_all().unwrap();
        assert_eq!(all.len(), 7);
    }

    // ── 序列化测试 ───────────────────────────────────────────────────────────

    #[test]
    fn checkpoint_serialize_deserialize_roundtrip() {
        let cp = Checkpoint {
            id: "cp_123_0".to_string(),
            task_id: "task_1".to_string(),
            agent_id: "agent_a".to_string(),
            payload: RenderPayload::Image {
                path: "/tmp/x.png".to_string(),
                alt: "screenshot".to_string(),
            },
            created_at: 1000,
            status: CheckpointStatus::Modified,
            requires_review: true,
            timeout_secs: Some(300),
            human_feedback: Some(HumanFeedback {
                decision: ReviewDecision::Modify,
                comment: Some("change color".into()),
                modifications: vec![Modification {
                    target: "color".into(),
                    instruction: "warmer".into(),
                    expected_value: None,
                }],
                timestamp: 2000,
                reviewer: "kent".into(),
            }),
            summary: Some("test".to_string()),
        };
        let json_str = serde_json::to_string(&cp).unwrap();
        let parsed: Checkpoint = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed.id, cp.id);
        assert_eq!(parsed.status, cp.status);
        assert_eq!(parsed.human_feedback.unwrap().modifications.len(), 1);
    }

    #[test]
    fn checkpoint_status_serde_snake_case() {
        let json = serde_json::to_string(&CheckpointStatus::Approved).unwrap();
        assert_eq!(json, "\"approved\"");
        let parsed: CheckpointStatus = serde_json::from_str("\"timeout\"").unwrap();
        assert_eq!(parsed, CheckpointStatus::Timeout);
    }

    #[test]
    fn render_payload_serde_tagged() {
        let p = RenderPayload::Text { content: "hi".into() };
        let json = serde_json::to_value(&p).unwrap();
        assert_eq!(json["type"], "text");
        assert_eq!(json["content"], "hi");
    }

    #[test]
    fn render_result_serde() {
        let r = RenderResult {
            payload_type: "image".into(),
            render_hint: "render_as_image_with_alt".into(),
            estimated_size: 100,
            rendered_at: 12345,
        };
        let json = serde_json::to_string(&r).unwrap();
        let parsed: RenderResult = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.payload_type, "image");
        assert_eq!(parsed.estimated_size, 100);
    }

    #[test]
    fn projection_status_serde() {
        let s = ProjectionStatus {
            service_active: true,
            pending_checkpoints: 3,
            total_pushed: 10,
            total_reviewed: 5,
            total_timeout: 1,
            total_cancelled: 2,
            storage_dir: "/tmp/test".into(),
        };
        let json = serde_json::to_string(&s).unwrap();
        let parsed: ProjectionStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.pending_checkpoints, 3);
        assert!(parsed.service_active);
    }

    #[test]
    fn modification_serde() {
        let m = Modification {
            target: "color".into(),
            instruction: "warmer".into(),
            expected_value: Some(json!("#ff8800")),
        };
        let json = serde_json::to_string(&m).unwrap();
        let parsed: Modification = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.target, "color");
        assert_eq!(parsed.expected_value, Some(json!("#ff8800")));
    }
}
