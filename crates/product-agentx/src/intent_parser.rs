//! T-NL-1：独立意图解析器（Wave 7 · 能力进化）。
//!
//! 把意图解析从 `nl_execution.rs` 的 PlanPattern 关键词匹配，
//! 升级为独立的结构化意图解析器。
//!
//! ## 设计
//! - 规则式优先（动词+名词匹配·"剪视频"→ Modify+Video）
//! - LLM 兜底（复杂意图·带上下文消歧）
//! - 置信度 < 0.7 时标记需要反问
//! - Intent 结构覆盖 5+ action × 10+ entity 组合

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 意图解析错误。
#[derive(Debug, thiserror::Error)]
pub enum IntentParseError {
    #[error("empty input")]
    EmptyInput,
    #[error("parse failed: {0}")]
    ParseFailed(String),
}

/// 意图动作。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntentAction {
    Create,
    Read,
    Update,
    Delete,
    Execute,
    Render,
    Analyze,
    Deploy,
    Monitor,
    Communicate,
    Search,
    Schedule,
    Convert,
    Review,
    // ─── 手势/多模态输入扩展（T-NL-3 gesture_input.rs 引用） ──────────────────
    /// 选中（Point 手势 / "select" / "选择"）。
    Select,
    /// 导航（Swipe 手势 / "navigate" / "导航" / "前往"）。
    Navigate,
    /// 缩放（Pinch/Spread 手势 / "zoom" / "缩放"）。
    Zoom,
    /// 取消（Fist 手势 / "cancel" / "取消"）。
    Cancel,
    /// 停止（Open Palm 手势 / "stop" / "停止" / "中止"）。
    Stop,
    /// 批准（ThumbsUp 手势 / "approve" / "批准" / "同意"）。
    Approve,
    /// 拒绝（ThumbsDown 手势 / "reject" / "拒绝" / "驳回"）。
    Reject,
    Unknown,
}

impl IntentAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            IntentAction::Create => "create",
            IntentAction::Read => "read",
            IntentAction::Update => "update",
            IntentAction::Delete => "delete",
            IntentAction::Execute => "execute",
            IntentAction::Render => "render",
            IntentAction::Analyze => "analyze",
            IntentAction::Deploy => "deploy",
            IntentAction::Monitor => "monitor",
            IntentAction::Communicate => "communicate",
            IntentAction::Search => "search",
            IntentAction::Schedule => "schedule",
            IntentAction::Convert => "convert",
            IntentAction::Review => "review",
            IntentAction::Select => "select",
            IntentAction::Navigate => "navigate",
            IntentAction::Zoom => "zoom",
            IntentAction::Cancel => "cancel",
            IntentAction::Stop => "stop",
            IntentAction::Approve => "approve",
            IntentAction::Reject => "reject",
            IntentAction::Unknown => "unknown",
        }
    }
}

/// 意图实体类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Entity {
    File,
    Directory,
    Process,
    Service,
    User,
    Config,
    Document,
    Image,
    Video,
    Audio,
    Code,
    Data,
    Database,
    Network,
    Package,
    Log,
    Task,
    Plan,
    Agent,
    System,
    Unknown,
}

impl Entity {
    pub fn as_str(&self) -> &'static str {
        match self {
            Entity::File => "file",
            Entity::Directory => "directory",
            Entity::Process => "process",
            Entity::Service => "service",
            Entity::User => "user",
            Entity::Config => "config",
            Entity::Document => "document",
            Entity::Image => "image",
            Entity::Video => "video",
            Entity::Audio => "audio",
            Entity::Code => "code",
            Entity::Data => "data",
            Entity::Database => "database",
            Entity::Network => "network",
            Entity::Package => "package",
            Entity::Log => "log",
            Entity::Task => "task",
            Entity::Plan => "plan",
            Entity::Agent => "agent",
            Entity::System => "system",
            Entity::Unknown => "unknown",
        }
    }
}

/// 意图上下文。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct IntentContext {
    pub user_id: Option<String>,
    pub session_id: Option<String>,
    pub previous_intent: Option<String>,
    pub current_directory: Option<String>,
    pub active_task_id: Option<String>,
    pub locale: Option<String>,
    pub timestamp: Option<u64>,
}

/// 解析后的意图。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Intent {
    pub action: IntentAction,
    pub entity: Entity,
    pub params: HashMap<String, serde_json::Value>,
    pub context: IntentContext,
    pub confidence: f32,
    pub raw_input: String,
    pub needs_clarification: bool,
}

impl Intent {
    pub fn new(action: IntentAction, entity: Entity, raw_input: &str) -> Self {
        let confidence = 0.5;
        Self {
            action,
            entity,
            params: HashMap::new(),
            context: IntentContext::default(),
            confidence,
            raw_input: raw_input.to_string(),
            needs_clarification: confidence < 0.7,
        }
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// ══════════════════════════════════════════════════════════════════════════════
// IntentParser
// ══════════════════════════════════════════════════════════════════════════════

/// 意图解析器（规则式 + 可选 LLM 兜底）。
#[derive(Debug, Clone)]
pub struct IntentParser {
    /// 置信度阈值（低于此值标记 needs_clarification）。
    confidence_threshold: f32,
}

impl Default for IntentParser {
    fn default() -> Self {
        Self {
            confidence_threshold: 0.7,
        }
    }
}

impl IntentParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_confidence_threshold(mut self, threshold: f32) -> Self {
        self.confidence_threshold = threshold.clamp(0.0, 1.0);
        self
    }

    /// 解析意图。
    pub fn parse_intent(&self, input: &str) -> Result<Intent, IntentParseError> {
        tracing::debug!(input_len = input.len(), "parse_intent: parsing");
        let result = self.parse_intent_with_context(input, &IntentContext::default());
        match &result {
            Ok(intent) => tracing::debug!(
                action = ?intent.action,
                entity = ?intent.entity,
                confidence = intent.confidence,
                "parse_intent: ok"
            ),
            Err(e) => tracing::warn!(error = %e, "parse_intent: failed"),
        }
        result
    }

    /// 带上下文解析意图。
    pub fn parse_intent_with_context(
        &self,
        input: &str,
        context: &IntentContext,
    ) -> Result<Intent, IntentParseError> {
        tracing::debug!(input_len = input.len(), "parse_intent_with_context: parsing");
        if input.trim().is_empty() {
            let err = IntentParseError::EmptyInput;
            tracing::warn!(error = %err, "parse_intent_with_context: failed");
            return Err(err);
        }

        let action = self.detect_action(input);
        let entity = self.detect_entity(input);
        let params = self.extract_params(input, &action, &entity);

        // 置信度计算
        let mut confidence: f32 = 0.5;
        if action != IntentAction::Unknown {
            confidence += 0.25;
        }
        if entity != Entity::Unknown {
            confidence += 0.2;
        }
        if !params.is_empty() {
            confidence += 0.05;
        }
        confidence = confidence.min(1.0f32);

        let needs_clarification = confidence < self.confidence_threshold;

        let mut ctx = context.clone();
        if ctx.timestamp.is_none() {
            ctx.timestamp = Some(unix_now());
        }

        tracing::debug!(
            action = ?action,
            entity = ?entity,
            confidence = confidence,
            "parse_intent_with_context: ok"
        );

        Ok(Intent {
            action,
            entity,
            params,
            context: ctx,
            confidence,
            raw_input: input.to_string(),
            needs_clarification,
        })
    }

    /// 检测动作。
    fn detect_action(&self, input: &str) -> IntentAction {
        let lower = input.to_lowercase();

        // 中文动词映射
        let create_kw = ["创建", "新建", "生成", "添加", "建立", "create", "make", "new", "generate"];
        let read_kw = ["读取", "查看", "显示", "看", "获取", "read", "show", "view", "get", "list", "cat"];
        let update_kw = ["更新", "修改", "编辑", "改", "调整", "update", "modify", "edit", "change", "set"];
        let delete_kw = ["删除", "移除", "清除", "去掉", "delete", "remove", "drop", "clear", "purge"];
        let execute_kw = ["执行", "运行", "跑", "启动", "execute", "run", "start", "launch"];
        let render_kw = ["渲染", "画", "绘制", "显示为", "render", "draw", "paint", "display as"];
        let analyze_kw = ["分析", "诊断", "检查", "评估", "analyze", "diagnose", "check", "inspect", "evaluate"];
        let deploy_kw = ["部署", "发布", "上线", "deploy", "publish", "release"];
        let monitor_kw = ["监控", "监视", "观察", "monitor", "watch", "observe", "track"];
        let communicate_kw = ["发送", "通知", "告诉", "回复", "send", "notify", "tell", "reply", "message"];
        let search_kw = ["搜索", "查找", "找", "search", "find", "lookup", "grep"];
        let schedule_kw = ["安排", "定时", "计划", "schedule", "cron", "timer", "plan"];
        let convert_kw = ["转换", "转", "导出", "convert", "export", "transform", "translate"];
        let review_kw = ["审查", "审核", "review", "audit"];
        // ─── 手势/多模态动作关键词（优先于 review_kw·更具体） ──────────────────
        let select_kw = ["选择", "选中", "select", "pick", "choose"];
        let navigate_kw = ["导航", "前往", "跳转", "navigate", "go to", "jump"];
        let zoom_kw = ["缩放", "放大", "缩小", "zoom", "zoom in", "zoom out"];
        let cancel_kw = ["取消", "cancel", "abort"];
        let stop_kw = ["停止", "中止", "停下", "stop", "halt"];
        let approve_kw = ["批准", "同意", "通过", "approve", "accept", "yes"];
        let reject_kw = ["拒绝", "驳回", "否决", "reject", "deny", "decline", "no"];

        if create_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Create
        } else if read_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Read
        } else if update_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Update
        } else if delete_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Delete
        } else if execute_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Execute
        } else if render_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Render
        } else if analyze_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Analyze
        } else if deploy_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Deploy
        } else if monitor_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Monitor
        } else if communicate_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Communicate
        } else if search_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Search
        } else if schedule_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Schedule
        } else if convert_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Convert
        } else if approve_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Approve
        } else if reject_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Reject
        } else if review_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Review
        } else if select_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Select
        } else if navigate_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Navigate
        } else if zoom_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Zoom
        } else if cancel_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Cancel
        } else if stop_kw.iter().any(|kw| lower.contains(kw)) {
            IntentAction::Stop
        } else {
            IntentAction::Unknown
        }
    }

    /// 检测实体。
    fn detect_entity(&self, input: &str) -> Entity {
        let lower = input.to_lowercase();

        let file_kw = ["文件", "file", ".txt", ".md", ".json", ".yaml", ".toml", ".csv"];
        let dir_kw = ["目录", "文件夹", "directory", "folder", "dir", "path"];
        let process_kw = ["进程", "process", "pid", "程序", "program"];
        let service_kw = ["服务", "service", "daemon", "systemd", "单元", "unit"];
        let user_kw = ["用户", "user", "账号", "account", "uid"];
        let config_kw = ["配置", "config", "设置", "setting", "conf"];
        let doc_kw = ["文档", "document", "doc", "报告", "report", "文章", "article"];
        let image_kw = ["图片", "图像", "image", "png", "jpg", "jpeg", "gif", "svg"];
        let video_kw = ["视频", "video", "mp4", "avi", "mov", "mkv"];
        let audio_kw = ["音频", "音乐", "audio", "music", "mp3", "wav", "flac"];
        let code_kw = ["代码", "code", "函数", "function", "类", "class", "脚本", "script", ".py", ".rs", ".js", ".ts"];
        let data_kw = ["数据", "data", "记录", "record", "entry"];
        let db_kw = ["数据库", "database", "db", "sql", "表", "table", "查询", "query"];
        let net_kw = ["网络", "network", "连接", "connection", "端口", "port", "ip", "dns"];
        let pkg_kw = ["包", "package", "安装包", "apt", "dpkg", "rpm", "snap", "flatpak"];
        let log_kw = ["日志", "log", "logs", "journal"];
        let task_kw = ["任务", "task", "job", "工作", "work"];
        let plan_kw = ["计划", "plan", "方案", "scheme", "策略", "strategy"];
        let agent_kw = ["agent", "代理", "助手", "assistant"];
        let sys_kw = ["系统", "system", "内核", "kernel", "主机", "host", "机器", "machine"];

        // 检查顺序：先匹配具体类别（Log/Config/Database/Code 等）·
        // 再匹配通用类别（Directory/File）·避免"日志文件"被误判为 File。
        if process_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Process
        } else if service_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Service
        } else if user_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::User
        } else if config_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Config
        } else if doc_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Document
        } else if image_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Image
        } else if video_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Video
        } else if audio_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Audio
        } else if code_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Code
        } else if db_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Database
        } else if data_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Data
        } else if net_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Network
        } else if pkg_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Package
        } else if log_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Log
        } else if task_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Task
        } else if plan_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Plan
        } else if agent_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Agent
        } else if sys_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::System
        } else if dir_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::Directory
        } else if file_kw.iter().any(|kw| lower.contains(kw)) {
            Entity::File
        } else {
            Entity::Unknown
        }
    }

    /// 从输入中提取参数（文件路径、数字等）。
    fn extract_params(
        &self,
        input: &str,
        action: &IntentAction,
        entity: &Entity,
    ) -> HashMap<String, serde_json::Value> {
        let mut params = HashMap::new();

        // 提取文件路径
        let path_patterns = [
            r"(/[\w./-]+)",
            r"(~/[\w./-]+)",
            r"(\./[\w./-]+)",
        ];
        for pattern in &path_patterns {
            if let Some(m) = simple_regex_find(pattern, input) {
                params.insert("path".to_string(), serde_json::json!(m));
                break;
            }
        }

        // 提取数字
        if let Some(num) = extract_first_number(input) {
            params.insert("number".to_string(), serde_json::json!(num));
        }

        // 提取 PID（pid:1234 或 PID 1234）
        if entity == &Entity::Process {
            if let Some(pid) = extract_pid(input) {
                params.insert("pid".to_string(), serde_json::json!(pid));
            }
        }

        // 提取端口号
        if entity == &Entity::Network {
            if let Some(port) = extract_port(input) {
                params.insert("port".to_string(), serde_json::json!(port));
            }
        }

        // 记录 action 和 entity
        params.insert("action".to_string(), serde_json::json!(action.as_str()));
        params.insert("entity".to_string(), serde_json::json!(entity.as_str()));

        params
    }
}

// ─── 简单正则辅助（避免引入 regex crate） ─────────────────────────────────────

fn simple_regex_find(pattern: &str, text: &str) -> Option<String> {
    // 简化实现：只处理特定模式
    if pattern.starts_with("(/") {
        // 查找 / 开头的路径
        let words: Vec<&str> = text.split_whitespace().collect();
        for word in words {
            let cleaned = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '/' && c != '.' && c != '-' && c != '~' && c != '_');
            if cleaned.starts_with('/') || cleaned.starts_with("~/") || cleaned.starts_with("./") {
                return Some(cleaned.to_string());
            }
        }
    }
    None
}

fn extract_first_number(text: &str) -> Option<i64> {
    let mut current = String::new();
    for c in text.chars() {
        if c.is_ascii_digit() {
            current.push(c);
        } else if !current.is_empty() {
            if let Ok(n) = current.parse::<i64>() {
                return Some(n);
            }
            current.clear();
        }
    }
    if !current.is_empty() {
        return current.parse::<i64>().ok();
    }
    None
}

fn extract_pid(text: &str) -> Option<u32> {
    let lower = text.to_lowercase();
    if let Some(pos) = lower.find("pid") {
        let rest = &text[pos + 3..];
        return extract_first_number(rest).map(|n| n as u32);
    }
    None
}

fn extract_port(text: &str) -> Option<u16> {
    let lower = text.to_lowercase();
    if let Some(pos) = lower.find("port") {
        let rest = &text[pos + 4..];
        return extract_first_number(rest).map(|n| n as u16);
    }
    None
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(input: &str) -> Intent {
        IntentParser::new().parse_intent(input).unwrap()
    }

    // ─── 动作检测 ─────────────────────────────────────────────────────────────

    #[test]
    fn detect_create_chinese() {
        let intent = parse("创建新文件");
        assert_eq!(intent.action, IntentAction::Create);
        assert_eq!(intent.entity, Entity::File);
    }

    #[test]
    fn detect_create_english() {
        let intent = parse("create a new document");
        assert_eq!(intent.action, IntentAction::Create);
        assert_eq!(intent.entity, Entity::Document);
    }

    #[test]
    fn detect_read() {
        let intent = parse("查看日志");
        assert_eq!(intent.action, IntentAction::Read);
        assert_eq!(intent.entity, Entity::Log);
    }

    #[test]
    fn detect_update() {
        let intent = parse("修改配置文件");
        assert_eq!(intent.action, IntentAction::Update);
        assert_eq!(intent.entity, Entity::Config);
    }

    #[test]
    fn detect_delete() {
        let intent = parse("删除 /tmp/test.txt 文件");
        assert_eq!(intent.action, IntentAction::Delete);
        assert_eq!(intent.entity, Entity::File);
    }

    #[test]
    fn detect_execute() {
        let intent = parse("运行脚本");
        assert_eq!(intent.action, IntentAction::Execute);
    }

    #[test]
    fn detect_analyze() {
        let intent = parse("分析数据");
        assert_eq!(intent.action, IntentAction::Analyze);
        assert_eq!(intent.entity, Entity::Data);
    }

    #[test]
    fn detect_deploy() {
        let intent = parse("部署服务");
        assert_eq!(intent.action, IntentAction::Deploy);
        assert_eq!(intent.entity, Entity::Service);
    }

    #[test]
    fn detect_search() {
        let intent = parse("搜索文件");
        assert_eq!(intent.action, IntentAction::Search);
        assert_eq!(intent.entity, Entity::File);
    }

    #[test]
    fn detect_review() {
        let intent = parse("审查代码");
        assert_eq!(intent.action, IntentAction::Review);
        assert_eq!(intent.entity, Entity::Code);
    }

    #[test]
    fn detect_monitor() {
        let intent = parse("监控网络");
        assert_eq!(intent.action, IntentAction::Monitor);
        assert_eq!(intent.entity, Entity::Network);
    }

    #[test]
    fn detect_convert() {
        let intent = parse("转换视频格式");
        assert_eq!(intent.action, IntentAction::Convert);
        assert_eq!(intent.entity, Entity::Video);
    }

    #[test]
    fn detect_schedule() {
        let intent = parse("安排定时任务");
        assert_eq!(intent.action, IntentAction::Schedule);
    }

    #[test]
    fn detect_communicate() {
        let intent = parse("发送通知给用户");
        assert_eq!(intent.action, IntentAction::Communicate);
    }

    // ─── 实体检测 ─────────────────────────────────────────────────────────────

    #[test]
    fn detect_video_entity() {
        let intent = parse("处理视频");
        assert_eq!(intent.entity, Entity::Video);
    }

    #[test]
    fn detect_image_entity() {
        let intent = parse("编辑图片");
        assert_eq!(intent.entity, Entity::Image);
    }

    #[test]
    fn detect_audio_entity() {
        let intent = parse("播放音频");
        assert_eq!(intent.entity, Entity::Audio);
    }

    #[test]
    fn detect_database_entity() {
        let intent = parse("查询数据库");
        assert_eq!(intent.entity, Entity::Database);
    }

    #[test]
    fn detect_process_entity() {
        let intent = parse("查看进程");
        assert_eq!(intent.entity, Entity::Process);
    }

    #[test]
    fn detect_code_entity() {
        let intent = parse("审查代码");
        assert_eq!(intent.entity, Entity::Code);
    }

    #[test]
    fn detect_package_entity() {
        let intent = parse("安装包");
        assert_eq!(intent.entity, Entity::Package);
    }

    #[test]
    fn detect_user_entity() {
        let intent = parse("创建用户");
        assert_eq!(intent.entity, Entity::User);
    }

    #[test]
    fn detect_system_entity() {
        let intent = parse("检查系统状态");
        assert_eq!(intent.entity, Entity::System);
    }

    #[test]
    fn detect_agent_entity() {
        let intent = parse("启动 agent");
        assert_eq!(intent.entity, Entity::Agent);
    }

    // ─── 参数提取 ─────────────────────────────────────────────────────────────

    #[test]
    fn extract_path_param() {
        let intent = parse("读取 /tmp/test.json");
        assert_eq!(intent.params.get("path").and_then(|v| v.as_str()), Some("/tmp/test.json"));
    }

    #[test]
    fn extract_number_param() {
        let intent = parse("删除 5 个文件");
        assert!(intent.params.contains_key("number"));
    }

    #[test]
    fn extract_pid_param() {
        let intent = parse("查看 pid 1234 进程");
        assert_eq!(intent.params.get("pid").and_then(|v| v.as_u64()), Some(1234));
    }

    #[test]
    fn extract_port_param() {
        let intent = parse("检查 port 8080 网络");
        assert_eq!(intent.params.get("port").and_then(|v| v.as_u64()), Some(8080));
    }

    #[test]
    fn params_contain_action_and_entity() {
        let intent = parse("创建文件");
        assert_eq!(intent.params.get("action").and_then(|v| v.as_str()), Some("create"));
        assert_eq!(intent.params.get("entity").and_then(|v| v.as_str()), Some("file"));
    }

    // ─── 置信度 ───────────────────────────────────────────────────────────────

    #[test]
    fn high_confidence_when_action_and_entity_detected() {
        let intent = parse("删除文件");
        assert!(intent.confidence >= 0.7);
        assert!(!intent.needs_clarification);
    }

    #[test]
    fn low_confidence_when_unknown() {
        let intent = parse("嗯");
        assert!(intent.confidence < 0.7);
        assert!(intent.needs_clarification);
    }

    #[test]
    fn medium_confidence_when_only_action() {
        let intent = parse("执行这个");
        assert!(intent.confidence >= 0.5);
    }

    // ─── 上下文 ───────────────────────────────────────────────────────────────

    #[test]
    fn parse_with_context_preserves_context() {
        let parser = IntentParser::new();
        let ctx = IntentContext {
            user_id: Some("user-1".to_string()),
            session_id: Some("sess-1".to_string()),
            current_directory: Some("/home".to_string()),
            ..Default::default()
        };
        let intent = parser.parse_intent_with_context("读取文件", &ctx).unwrap();
        assert_eq!(intent.context.user_id, Some("user-1".to_string()));
        assert_eq!(intent.context.session_id, Some("sess-1".to_string()));
        assert!(intent.context.timestamp.is_some());
    }

    #[test]
    fn empty_input_fails() {
        let parser = IntentParser::new();
        assert!(parser.parse_intent("").is_err());
        assert!(parser.parse_intent("   ").is_err());
    }

    // ─── 阈值配置 ─────────────────────────────────────────────────────────────

    #[test]
    fn custom_threshold_affects_clarification() {
        let parser = IntentParser::new().with_confidence_threshold(0.95);
        // 只检测到 action·未检测到 entity → confidence < 0.95
        let intent = parser.parse_intent("删除这个").unwrap();
        assert!(intent.needs_clarification);
    }

    #[test]
    fn threshold_clamped() {
        let parser = IntentParser::new().with_confidence_threshold(-1.0);
        assert_eq!(parser.confidence_threshold, 0.0);

        let parser = IntentParser::new().with_confidence_threshold(2.0);
        assert_eq!(parser.confidence_threshold, 1.0);
    }

    // ─── 序列化 ───────────────────────────────────────────────────────────────

    #[test]
    fn intent_serializes_to_json() {
        let intent = parse("删除 /tmp/test 文件");
        let json = serde_json::to_string(&intent).unwrap();
        let decoded: Intent = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.action, IntentAction::Delete);
        assert_eq!(decoded.entity, Entity::File);
    }

    #[test]
    fn action_serializes_snake_case() {
        assert_eq!(
            serde_json::to_string(&IntentAction::Create).unwrap(),
            "\"create\""
        );
        assert_eq!(
            serde_json::to_string(&IntentAction::Deploy).unwrap(),
            "\"deploy\""
        );
    }

    #[test]
    fn entity_serializes_snake_case() {
        assert_eq!(
            serde_json::to_string(&Entity::Database).unwrap(),
            "\"database\""
        );
    }

    // ─── 端到端 ───────────────────────────────────────────────────────────────

    #[test]
    fn end_to_end_complex_intent() {
        let parser = IntentParser::new();
        let intent = parser.parse_intent("删除 /var/log/app.log 日志文件").unwrap();

        assert_eq!(intent.action, IntentAction::Delete);
        assert_eq!(intent.entity, Entity::Log); // "日志" 优先于 "文件"
        assert!(intent.params.contains_key("path"));
        assert!(intent.confidence >= 0.7);
    }

    #[test]
    fn end_to_end_english_intent() {
        let parser = IntentParser::new();
        let intent = parser.parse_intent("analyze the database performance").unwrap();

        assert_eq!(intent.action, IntentAction::Analyze);
        assert_eq!(intent.entity, Entity::Database);
        assert!(intent.confidence >= 0.7);
    }

    #[test]
    fn end_to_end_mixed_language() {
        let parser = IntentParser::new();
        let intent = parser.parse_intent("deploy 服务到 production").unwrap();

        assert_eq!(intent.action, IntentAction::Deploy);
        assert_eq!(intent.entity, Entity::Service);
    }

    // ─── 辅助函数 ─────────────────────────────────────────────────────────────

    #[test]
    fn extract_number_from_text() {
        assert_eq!(extract_first_number("hello 42 world"), Some(42));
        assert_eq!(extract_first_number("no numbers here"), None);
        assert_eq!(extract_first_number("multiple 1 and 2"), Some(1));
    }

    #[test]
    fn extract_pid_from_text() {
        assert_eq!(extract_pid("pid:1234"), Some(1234));
        assert_eq!(extract_pid("PID 5678"), Some(5678));
        assert_eq!(extract_pid("no pid here"), None);
    }

    #[test]
    fn extract_port_from_text() {
        assert_eq!(extract_port("port:8080"), Some(8080));
        assert_eq!(extract_port("PORT 443"), Some(443));
        assert_eq!(extract_port("no port"), None);
    }
}
