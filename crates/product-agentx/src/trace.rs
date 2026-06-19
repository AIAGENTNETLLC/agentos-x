//! F6 分布式 trace_id 跨进程传播。
//!
//! 当前 AgentX 内部有 `correlation_id`（conversation 链路）和 `request_id`（HTTP 单次），
//! 但**没有跨 dispatch handler → evidence → memory → receipt** 的统一 trace。结果是
//! 排查一次任务失败时要在 3-4 个目录的文件名里搜来搜去，运维成本高。
//!
//! 本模块定义 `TraceContext`，daemon dispatch 入口处自动生成，沿任务生命周期传递。
//! 落到 evidence payload / receipt JSON 后，可通过 `EvidenceStore::list_by_trace_id`
//! 一键拉出整条链。
//!
//! 兼容性：不动 DeliveryEvidence struct schema（避免迁移），trace_id 写在 `payload`
//! 对象的 `trace_id` 字段。`payload` 本来就是 `serde_json::Value`，零破坏。
//!
//! CLI 集成（`agentx trace <trace_id>`）单独迭代，本模块只提供数据层 API。

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Trace 上下文。dispatch 入口创建，handler 内传递，evidence/receipt 落字段。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TraceContext {
    /// 当前 trace 的 ID，格式 `trace-<uuid>`。
    pub trace_id: String,
    /// 父 trace（如有）。Daemon 收到 IM 上游传来的 trace_id 时填入。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_trace_id: Option<String>,
    /// trace 起点时间，用于 RTT 统计。
    pub started_at: DateTime<Utc>,
    /// 触发源（"platform_poll" / "local_task_file" / "im_push" / "manual"）
    pub source: String,
}

impl TraceContext {
    /// 新生 root trace。daemon 在每次 dispatch 入口调用。
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            trace_id: format!("trace-{}", uuid::Uuid::new_v4()),
            parent_trace_id: None,
            started_at: Utc::now(),
            source: source.into(),
        }
    }

    /// 从上游传来的 trace_id 继承。如果上游字符串为空或不合法，退回到 new()。
    pub fn from_upstream(upstream_trace_id: &str, source: impl Into<String>) -> Self {
        let upstream = upstream_trace_id.trim();
        if upstream.is_empty() {
            return Self::new(source);
        }
        Self {
            trace_id: format!("trace-{}", uuid::Uuid::new_v4()),
            parent_trace_id: Some(upstream.to_string()),
            started_at: Utc::now(),
            source: source.into(),
        }
    }

    /// 把 trace_id（含 parent）注入一个已有 JSON 对象。
    ///
    /// 用法：handler 构造完 result JSON 之前调本方法，trace 字段会作为顶层 key 写入。
    /// 已存在的 `trace_id` / `parent_trace_id` 字段会被覆盖（trace 是权威源）。
    pub fn inject_into(&self, value: &mut serde_json::Value) {
        let Some(obj) = value.as_object_mut() else {
            return;
        };
        obj.insert(
            "trace_id".to_string(),
            serde_json::Value::String(self.trace_id.clone()),
        );
        if let Some(parent) = &self.parent_trace_id {
            obj.insert(
                "parent_trace_id".to_string(),
                serde_json::Value::String(parent.clone()),
            );
        }
    }

    /// 从一个 JSON 对象的 `trace_id` 字段读取（如果有），用于 evidence payload 反向查询。
    pub fn extract_trace_id(value: &serde_json::Value) -> Option<String> {
        value
            .as_object()?
            .get("trace_id")?
            .as_str()
            .map(|s| s.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn new_trace_has_unique_id_with_prefix() {
        let t1 = TraceContext::new("test");
        let t2 = TraceContext::new("test");
        assert!(t1.trace_id.starts_with("trace-"));
        assert_ne!(t1.trace_id, t2.trace_id);
        assert!(t1.parent_trace_id.is_none());
    }

    #[test]
    fn from_upstream_captures_parent() {
        let trace = TraceContext::from_upstream("trace-parent-abc", "im_push");
        assert_eq!(trace.parent_trace_id.as_deref(), Some("trace-parent-abc"));
        assert!(trace.trace_id.starts_with("trace-"));
        assert_ne!(trace.trace_id, "trace-parent-abc");
        assert_eq!(trace.source, "im_push");
    }

    #[test]
    fn from_upstream_with_empty_string_creates_root() {
        let trace = TraceContext::from_upstream("", "fallback");
        assert!(trace.parent_trace_id.is_none());

        let trace2 = TraceContext::from_upstream("   ", "fallback");
        assert!(trace2.parent_trace_id.is_none());
    }

    #[test]
    fn inject_adds_trace_id_and_parent_to_object() {
        let trace = TraceContext::from_upstream("trace-parent-x", "test");
        let mut value = json!({"task_id": "t1", "result": "ok"});
        trace.inject_into(&mut value);
        let obj = value.as_object().unwrap();
        assert_eq!(obj["trace_id"], trace.trace_id);
        assert_eq!(obj["parent_trace_id"], "trace-parent-x");
        assert_eq!(obj["task_id"], "t1"); // 原字段保留
    }

    #[test]
    fn inject_overwrites_existing_trace_id_field() {
        let trace = TraceContext::new("test");
        let mut value = json!({"trace_id": "trace-old", "task_id": "t1"});
        trace.inject_into(&mut value);
        assert_eq!(value["trace_id"], trace.trace_id);
        assert_ne!(value["trace_id"], "trace-old");
    }

    #[test]
    fn inject_into_non_object_is_noop() {
        let trace = TraceContext::new("test");
        let mut value = json!("plain string");
        trace.inject_into(&mut value); // 不应 panic
        assert_eq!(value, json!("plain string"));
    }

    #[test]
    fn extract_returns_some_when_present() {
        let value = json!({"trace_id": "trace-abc", "other": "x"});
        assert_eq!(
            TraceContext::extract_trace_id(&value),
            Some("trace-abc".to_string())
        );
    }

    #[test]
    fn extract_returns_none_when_absent_or_non_string() {
        assert!(TraceContext::extract_trace_id(&json!({})).is_none());
        assert!(TraceContext::extract_trace_id(&json!({"trace_id": 42})).is_none());
        assert!(TraceContext::extract_trace_id(&json!("not an object")).is_none());
    }

    #[test]
    fn trace_id_no_omit_in_serde() {
        // trace_id 必须始终出现在序列化结果里（不能 skip）
        let trace = TraceContext::new("test");
        let json_str = serde_json::to_string(&trace).unwrap();
        assert!(json_str.contains("\"trace_id\""));
        assert!(json_str.contains("\"source\""));
    }

    #[test]
    fn parent_trace_id_omitted_when_none() {
        let trace = TraceContext::new("test");
        let json_str = serde_json::to_string(&trace).unwrap();
        assert!(!json_str.contains("parent_trace_id"));
    }
}
