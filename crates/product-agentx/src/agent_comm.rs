use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CommError {
    #[error("storage error: {0}")]
    Storage(String),
    #[error("agent unreachable: {0}")]
    AgentUnreachable(String),
    #[error("message too large: {0} bytes, limit {1}")]
    MessageTooLarge(usize, usize),
    #[error("rate limited: {0} messages per {1}s")]
    RateLimited(u32, u64),
    #[error("serialization error: {0}")]
    Serialization(String),
    #[error("channel closed: {0}")]
    ChannelClosed(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MessagePriority {
    Low,
    Normal,
    High,
    Urgent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MessageStatus {
    Pending,
    Sent,
    Delivered,
    Acked,
    Failed,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChannelType {
    Direct,
    Broadcast,
    Topic,
    Fleet,
    Organization,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AgentMessage {
    pub message_id: String,
    pub channel: ChannelType,
    pub sender_agin: String,
    pub recipient_agin: Option<String>,
    pub topic: Option<String>,
    pub payload: String,
    pub content_type: String,
    pub priority: MessagePriority,
    pub status: MessageStatus,
    pub created_at: DateTime<Utc>,
    pub sent_at: Option<DateTime<Utc>>,
    pub delivered_at: Option<DateTime<Utc>>,
    pub acked_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub correlation_id: Option<String>,
    pub reply_to: Option<String>,
    pub metadata: HashMap<String, String>,
}

impl AgentMessage {
    pub fn new_direct(sender: &str, recipient: &str, payload: &str) -> Self {
        Self {
            message_id: format!("msg-{}", uuid::Uuid::new_v4()),
            channel: ChannelType::Direct,
            sender_agin: sender.to_string(),
            recipient_agin: Some(recipient.to_string()),
            topic: None,
            payload: payload.to_string(),
            content_type: "text/plain".to_string(),
            priority: MessagePriority::Normal,
            status: MessageStatus::Pending,
            created_at: Utc::now(),
            sent_at: None,
            delivered_at: None,
            acked_at: None,
            expires_at: None,
            correlation_id: None,
            reply_to: None,
            metadata: HashMap::new(),
        }
    }

    pub fn new_broadcast(sender: &str, payload: &str) -> Self {
        Self {
            message_id: format!("msg-{}", uuid::Uuid::new_v4()),
            channel: ChannelType::Broadcast,
            sender_agin: sender.to_string(),
            recipient_agin: None,
            topic: None,
            payload: payload.to_string(),
            content_type: "text/plain".to_string(),
            priority: MessagePriority::Normal,
            status: MessageStatus::Pending,
            created_at: Utc::now(),
            sent_at: None,
            delivered_at: None,
            acked_at: None,
            expires_at: None,
            correlation_id: None,
            reply_to: None,
            metadata: HashMap::new(),
        }
    }

    pub fn new_topic(sender: &str, topic: &str, payload: &str) -> Self {
        Self {
            message_id: format!("msg-{}", uuid::Uuid::new_v4()),
            channel: ChannelType::Topic,
            sender_agin: sender.to_string(),
            recipient_agin: None,
            topic: Some(topic.to_string()),
            payload: payload.to_string(),
            content_type: "text/plain".to_string(),
            priority: MessagePriority::Normal,
            status: MessageStatus::Pending,
            created_at: Utc::now(),
            sent_at: None,
            delivered_at: None,
            acked_at: None,
            expires_at: None,
            correlation_id: None,
            reply_to: None,
            metadata: HashMap::new(),
        }
    }

    pub fn with_priority(mut self, priority: MessagePriority) -> Self {
        self.priority = priority;
        self
    }

    pub fn with_expiry(mut self, ttl_seconds: u64) -> Self {
        self.expires_at = Some(self.created_at + chrono::Duration::seconds(ttl_seconds as i64));
        self
    }

    pub fn with_correlation(mut self, correlation_id: &str) -> Self {
        self.correlation_id = Some(correlation_id.to_string());
        self
    }

    pub fn with_reply_to(mut self, reply_to: &str) -> Self {
        self.reply_to = Some(reply_to.to_string());
        self
    }

    pub fn with_content_type(mut self, ct: &str) -> Self {
        self.content_type = ct.to_string();
        self
    }

    pub fn with_metadata(mut self, key: &str, value: &str) -> Self {
        self.metadata.insert(key.to_string(), value.to_string());
        self
    }

    pub fn is_expired(&self) -> bool {
        self.expires_at
            .map(|exp| Utc::now() >= exp)
            .unwrap_or(false)
    }

    pub fn mark_sent(&mut self) {
        self.status = MessageStatus::Sent;
        self.sent_at = Some(Utc::now());
    }

    pub fn mark_delivered(&mut self) {
        self.status = MessageStatus::Delivered;
        self.delivered_at = Some(Utc::now());
    }

    pub fn mark_acked(&mut self) {
        self.status = MessageStatus::Acked;
        self.acked_at = Some(Utc::now());
    }

    pub fn mark_failed(&mut self) {
        self.status = MessageStatus::Failed;
    }
}

// 🔴 B-7 退役 AgentCommManager（2026-07-02）：
// 原 AgentCommManager / CommProfile / CommReport / ChannelSubscription 已删除。
// 通信统一改走 FleetRoster::route 真路由（local FunctionalAgentRoster 投递 + remote peer
// 记录 + spool 离线 peer）·由 RuntimeShell.fleet_roster 承载·tool_executor 经
// `with_fleet_roster()` 注入。保留 CommError / MessagePriority / MessageStatus /
// ChannelType / AgentMessage 供 fleet_roster / tcp / ipc / functional_agent 复用。

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_message_creation_direct() {
        let msg = AgentMessage::new_direct("sender-agin", "recv-agin", "hello");
        assert_eq!(msg.channel, ChannelType::Direct);
        assert_eq!(msg.sender_agin, "sender-agin");
        assert_eq!(msg.recipient_agin, Some("recv-agin".to_string()));
        assert_eq!(msg.payload, "hello");
        assert_eq!(msg.status, MessageStatus::Pending);
    }

    #[test]
    fn test_message_creation_broadcast() {
        let msg = AgentMessage::new_broadcast("sender-agin", "announcement");
        assert_eq!(msg.channel, ChannelType::Broadcast);
        assert_eq!(msg.recipient_agin, None);
    }

    #[test]
    fn test_message_creation_topic() {
        let msg = AgentMessage::new_topic("sender-agin", "alerts", "alert!");
        assert_eq!(msg.channel, ChannelType::Topic);
        assert_eq!(msg.topic, Some("alerts".to_string()));
    }

    #[test]
    fn test_message_builder_pattern() {
        let msg = AgentMessage::new_direct("a", "b", "data")
            .with_priority(MessagePriority::Urgent)
            .with_expiry(60)
            .with_correlation("corr-123")
            .with_reply_to("msg-456")
            .with_content_type("application/json")
            .with_metadata("trace_id", "trace-789");

        assert_eq!(msg.priority, MessagePriority::Urgent);
        assert!(msg.expires_at.is_some());
        assert_eq!(msg.correlation_id, Some("corr-123".to_string()));
        assert_eq!(msg.reply_to, Some("msg-456".to_string()));
        assert_eq!(msg.content_type, "application/json");
        assert_eq!(msg.metadata.get("trace_id"), Some(&"trace-789".to_string()));
    }

    #[test]
    fn test_message_status_transitions() {
        let mut msg = AgentMessage::new_direct("a", "b", "hello");
        assert_eq!(msg.status, MessageStatus::Pending);

        msg.mark_sent();
        assert_eq!(msg.status, MessageStatus::Sent);
        assert!(msg.sent_at.is_some());

        msg.mark_delivered();
        assert_eq!(msg.status, MessageStatus::Delivered);
        assert!(msg.delivered_at.is_some());

        msg.mark_acked();
        assert_eq!(msg.status, MessageStatus::Acked);
        assert!(msg.acked_at.is_some());
    }

    #[test]
    fn test_message_expiry() {
        let msg = AgentMessage::new_direct("a", "b", "hello").with_expiry(0);
        assert!(msg.is_expired());
    }
}
