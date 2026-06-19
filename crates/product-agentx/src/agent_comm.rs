use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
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

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ChannelSubscription {
    pub subscription_id: String,
    pub channel: ChannelType,
    pub topic: Option<String>,
    pub subscriber_agin: String,
    pub subscribed_at: DateTime<Utc>,
    pub active: bool,
    pub filter: Option<String>,
}

impl ChannelSubscription {
    pub fn new(channel: ChannelType, subscriber: &str, topic: Option<&str>) -> Self {
        Self {
            subscription_id: format!("sub-{}", uuid::Uuid::new_v4()),
            channel,
            topic: topic.map(|t| t.to_string()),
            subscriber_agin: subscriber.to_string(),
            subscribed_at: Utc::now(),
            active: true,
            filter: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CommProfile {
    pub agent_agin: String,
    pub max_message_size_bytes: usize,
    pub rate_limit_per_second: u32,
    pub default_ttl_seconds: u64,
    pub enable_broadcast: bool,
    pub enable_topic: bool,
    pub subscribed_topics: Vec<String>,
    pub known_peers: Vec<String>,
    pub total_sent: u64,
    pub total_received: u64,
    pub total_acked: u64,
}

impl CommProfile {
    pub fn new(agent_agin: &str) -> Self {
        Self {
            agent_agin: agent_agin.to_string(),
            max_message_size_bytes: 1024 * 1024,
            rate_limit_per_second: 100,
            default_ttl_seconds: 3600,
            enable_broadcast: true,
            enable_topic: true,
            subscribed_topics: Vec::new(),
            known_peers: Vec::new(),
            total_sent: 0,
            total_received: 0,
            total_acked: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CommReport {
    pub total_sent: u64,
    pub total_received: u64,
    pub total_acked: u64,
    pub total_failed: u64,
    pub total_expired: u64,
    pub pending_count: u32,
    pub subscriptions_active: u32,
    pub known_peers: u32,
    pub by_priority: HashMap<String, u64>,
    pub by_channel: HashMap<String, u64>,
}

pub struct AgentCommManager {
    storage_path: PathBuf,
    outbox: Vec<AgentMessage>,
    inbox: Vec<AgentMessage>,
    subscriptions: Vec<ChannelSubscription>,
    profile: Option<CommProfile>,
    sent_history: Vec<AgentMessage>,
}

impl AgentCommManager {
    pub fn new(storage_path: PathBuf) -> Self {
        Self {
            storage_path,
            outbox: Vec::new(),
            inbox: Vec::new(),
            subscriptions: Vec::new(),
            profile: None,
            sent_history: Vec::new(),
        }
    }

    pub fn load_state(&mut self) -> Result<(), CommError> {
        let outbox_file = self.storage_path.join("outbox.json");
        if outbox_file.exists() {
            let data = std::fs::read_to_string(&outbox_file)
                .map_err(|e| CommError::Storage(e.to_string()))?;
            self.outbox =
                serde_json::from_str(&data).map_err(|e| CommError::Serialization(e.to_string()))?;
        }

        let inbox_file = self.storage_path.join("inbox.json");
        if inbox_file.exists() {
            let data = std::fs::read_to_string(&inbox_file)
                .map_err(|e| CommError::Storage(e.to_string()))?;
            self.inbox =
                serde_json::from_str(&data).map_err(|e| CommError::Serialization(e.to_string()))?;
        }

        let subs_file = self.storage_path.join("subscriptions.json");
        if subs_file.exists() {
            let data = std::fs::read_to_string(&subs_file)
                .map_err(|e| CommError::Storage(e.to_string()))?;
            self.subscriptions =
                serde_json::from_str(&data).map_err(|e| CommError::Serialization(e.to_string()))?;
        }

        let profile_file = self.storage_path.join("comm_profile.json");
        if profile_file.exists() {
            let data = std::fs::read_to_string(&profile_file)
                .map_err(|e| CommError::Storage(e.to_string()))?;
            self.profile = Some(
                serde_json::from_str(&data).map_err(|e| CommError::Serialization(e.to_string()))?,
            );
        }

        let history_file = self.storage_path.join("sent_history.json");
        if history_file.exists() {
            let data = std::fs::read_to_string(&history_file)
                .map_err(|e| CommError::Storage(e.to_string()))?;
            self.sent_history =
                serde_json::from_str(&data).map_err(|e| CommError::Serialization(e.to_string()))?;
        }

        Ok(())
    }

    pub fn save_state(&self) -> Result<(), CommError> {
        std::fs::create_dir_all(&self.storage_path)
            .map_err(|e| CommError::Storage(e.to_string()))?;

        let outbox_data = serde_json::to_string_pretty(&self.outbox)
            .map_err(|e| CommError::Serialization(e.to_string()))?;
        std::fs::write(self.storage_path.join("outbox.json"), outbox_data)
            .map_err(|e| CommError::Storage(e.to_string()))?;

        let inbox_data = serde_json::to_string_pretty(&self.inbox)
            .map_err(|e| CommError::Serialization(e.to_string()))?;
        std::fs::write(self.storage_path.join("inbox.json"), inbox_data)
            .map_err(|e| CommError::Storage(e.to_string()))?;

        let subs_data = serde_json::to_string_pretty(&self.subscriptions)
            .map_err(|e| CommError::Serialization(e.to_string()))?;
        std::fs::write(self.storage_path.join("subscriptions.json"), subs_data)
            .map_err(|e| CommError::Storage(e.to_string()))?;

        if let Some(profile) = &self.profile {
            let profile_data = serde_json::to_string_pretty(profile)
                .map_err(|e| CommError::Serialization(e.to_string()))?;
            std::fs::write(self.storage_path.join("comm_profile.json"), profile_data)
                .map_err(|e| CommError::Storage(e.to_string()))?;
        }

        let history_data = serde_json::to_string_pretty(&self.sent_history)
            .map_err(|e| CommError::Serialization(e.to_string()))?;
        std::fs::write(self.storage_path.join("sent_history.json"), history_data)
            .map_err(|e| CommError::Storage(e.to_string()))?;

        Ok(())
    }

    pub fn init_profile(&mut self, agent_agin: &str) {
        self.profile = Some(CommProfile::new(agent_agin));
    }

    pub fn profile(&self) -> Option<&CommProfile> {
        self.profile.as_ref()
    }

    pub fn profile_mut(&mut self) -> Option<&mut CommProfile> {
        self.profile.as_mut()
    }

    pub fn send(&mut self, mut message: AgentMessage) -> Result<String, CommError> {
        if let Some(profile) = &self.profile {
            if message.payload.len() > profile.max_message_size_bytes {
                return Err(CommError::MessageTooLarge(
                    message.payload.len(),
                    profile.max_message_size_bytes,
                ));
            }
        }

        if message.is_expired() {
            message.status = MessageStatus::Expired;
            return Err(CommError::AgentUnreachable(
                "message already expired".to_string(),
            ));
        }

        message.mark_sent();
        let msg_id = message.message_id.clone();
        self.outbox.push(message);

        if let Some(profile) = &mut self.profile {
            profile.total_sent += 1;
        }

        Ok(msg_id)
    }

    pub fn receive(&mut self, mut message: AgentMessage) -> Result<(), CommError> {
        if message.is_expired() {
            message.status = MessageStatus::Expired;
            return Err(CommError::AgentUnreachable("message expired".to_string()));
        }

        message.mark_delivered();
        self.inbox.push(message);

        if let Some(profile) = &mut self.profile {
            profile.total_received += 1;
        }

        Ok(())
    }

    pub fn ack(&mut self, message_id: &str) -> Result<(), CommError> {
        if let Some(msg) = self.inbox.iter_mut().find(|m| m.message_id == message_id) {
            msg.mark_acked();
            if let Some(profile) = &mut self.profile {
                profile.total_acked += 1;
            }
            Ok(())
        } else {
            Err(CommError::AgentUnreachable(format!(
                "message not found: {}",
                message_id
            )))
        }
    }

    pub fn subscribe(&mut self, channel: ChannelType, topic: Option<&str>) -> String {
        let agin = self
            .profile
            .as_ref()
            .map(|p| p.agent_agin.clone())
            .unwrap_or_default();
        let sub = ChannelSubscription::new(channel, &agin, topic);
        let sub_id = sub.subscription_id.clone();

        if let (Some(topic_str), Some(profile)) = (topic, &mut self.profile) {
            if !profile.subscribed_topics.contains(&topic_str.to_string()) {
                profile.subscribed_topics.push(topic_str.to_string());
            }
        }

        self.subscriptions.push(sub);
        sub_id
    }

    pub fn unsubscribe(&mut self, subscription_id: &str) -> Result<(), CommError> {
        if let Some(sub) = self
            .subscriptions
            .iter_mut()
            .find(|s| s.subscription_id == subscription_id)
        {
            sub.active = false;
            Ok(())
        } else {
            Err(CommError::ChannelClosed(format!(
                "subscription not found: {}",
                subscription_id
            )))
        }
    }

    pub fn add_peer(&mut self, peer_agin: &str) {
        if let Some(profile) = &mut self.profile {
            if !profile.known_peers.contains(&peer_agin.to_string()) {
                profile.known_peers.push(peer_agin.to_string());
            }
        }
    }

    pub fn remove_peer(&mut self, peer_agin: &str) {
        if let Some(profile) = &mut self.profile {
            profile.known_peers.retain(|p| p != peer_agin);
        }
    }

    pub fn flush_outbox(&mut self) -> Vec<AgentMessage> {
        let messages: Vec<AgentMessage> = self
            .outbox
            .iter()
            .filter(|m| m.status == MessageStatus::Sent)
            .cloned()
            .collect();

        for msg in &mut self.outbox {
            if msg.status == MessageStatus::Sent {
                msg.mark_delivered();
                self.sent_history.push(msg.clone());
            }
        }

        self.outbox.retain(|m| m.status == MessageStatus::Pending);
        messages
    }

    pub fn process_inbox(&mut self) -> Vec<AgentMessage> {
        let messages: Vec<AgentMessage> = self
            .inbox
            .iter()
            .filter(|m| m.status == MessageStatus::Delivered && !m.is_expired())
            .cloned()
            .collect();
        messages
    }

    pub fn clean_expired(&mut self) -> (u32, u32) {
        let expired_outbox = self.outbox.iter().filter(|m| m.is_expired()).count() as u32;
        self.outbox.retain(|m| !m.is_expired());

        let expired_inbox = self.inbox.iter().filter(|m| m.is_expired()).count() as u32;
        self.inbox.retain(|m| !m.is_expired());

        (expired_outbox, expired_inbox)
    }

    pub fn generate_report(&self) -> CommReport {
        let mut by_priority: HashMap<String, u64> = HashMap::new();
        let mut by_channel: HashMap<String, u64> = HashMap::new();

        for msg in self.sent_history.iter().chain(self.outbox.iter()) {
            *by_priority
                .entry(format!("{:?}", msg.priority).to_lowercase())
                .or_insert(0) += 1;
            *by_channel
                .entry(format!("{:?}", msg.channel).to_lowercase())
                .or_insert(0) += 1;
        }

        CommReport {
            total_sent: self.profile.as_ref().map(|p| p.total_sent).unwrap_or(0),
            total_received: self.profile.as_ref().map(|p| p.total_received).unwrap_or(0),
            total_acked: self.profile.as_ref().map(|p| p.total_acked).unwrap_or(0),
            total_failed: self
                .outbox
                .iter()
                .filter(|m| m.status == MessageStatus::Failed)
                .count() as u64,
            total_expired: self.outbox.iter().filter(|m| m.is_expired()).count() as u64
                + self.inbox.iter().filter(|m| m.is_expired()).count() as u64,
            pending_count: self
                .outbox
                .iter()
                .filter(|m| m.status == MessageStatus::Pending)
                .count() as u32,
            subscriptions_active: self.subscriptions.iter().filter(|s| s.active).count() as u32,
            known_peers: self
                .profile
                .as_ref()
                .map(|p| p.known_peers.len())
                .unwrap_or(0) as u32,
            by_priority,
            by_channel,
        }
    }

    pub fn outbox(&self) -> &[AgentMessage] {
        &self.outbox
    }

    pub fn inbox(&self) -> &[AgentMessage] {
        &self.inbox
    }

    pub fn subscriptions(&self) -> &[ChannelSubscription] {
        &self.subscriptions
    }

    pub fn sent_history(&self) -> &[AgentMessage] {
        &self.sent_history
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile;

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

    #[test]
    fn test_send_message() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = AgentCommManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let msg = AgentMessage::new_direct("agent-1", "agent-2", "hello");
        let msg_id = mgr.send(msg).unwrap();
        assert!(!msg_id.is_empty());
        assert_eq!(mgr.outbox().len(), 1);
        assert_eq!(mgr.profile().unwrap().total_sent, 1);
    }

    #[test]
    fn test_send_message_too_large() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = AgentCommManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");
        mgr.profile_mut().unwrap().max_message_size_bytes = 10;

        let msg = AgentMessage::new_direct("a", "b", "this is way too large for the limit");
        let result = mgr.send(msg);
        assert!(result.is_err());
    }

    #[test]
    fn test_receive_and_ack() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = AgentCommManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let msg = AgentMessage::new_direct("agent-2", "agent-1", "hello");
        let msg_id = msg.message_id.clone();
        mgr.receive(msg).unwrap();
        assert_eq!(mgr.inbox().len(), 1);

        mgr.ack(&msg_id).unwrap();
        assert_eq!(
            mgr.inbox()
                .iter()
                .find(|m| m.message_id == msg_id)
                .unwrap()
                .status,
            MessageStatus::Acked
        );
    }

    #[test]
    fn test_subscribe_unsubscribe() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = AgentCommManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let sub_id = mgr.subscribe(ChannelType::Topic, Some("alerts"));
        assert_eq!(mgr.subscriptions().len(), 1);
        assert!(mgr.subscriptions()[0].active);

        mgr.unsubscribe(&sub_id).unwrap();
        assert!(!mgr.subscriptions()[0].active);
    }

    #[test]
    fn test_peer_management() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = AgentCommManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        mgr.add_peer("agent-2");
        mgr.add_peer("agent-3");
        assert_eq!(mgr.profile().unwrap().known_peers.len(), 2);

        mgr.add_peer("agent-2");
        assert_eq!(mgr.profile().unwrap().known_peers.len(), 2);

        mgr.remove_peer("agent-3");
        assert_eq!(mgr.profile().unwrap().known_peers.len(), 1);
    }

    #[test]
    fn test_flush_outbox() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = AgentCommManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        mgr.send(AgentMessage::new_direct("a", "b", "msg1"))
            .unwrap();
        mgr.send(AgentMessage::new_direct("a", "b", "msg2"))
            .unwrap();

        let flushed = mgr.flush_outbox();
        assert_eq!(flushed.len(), 2);
        assert_eq!(mgr.sent_history().len(), 2);
    }

    #[test]
    fn test_clean_expired() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = AgentCommManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let mut expired_msg = AgentMessage::new_direct("a", "b", "expired").with_expiry(0);
        expired_msg.status = MessageStatus::Delivered;
        expired_msg.delivered_at = Some(Utc::now());
        mgr.inbox.push(expired_msg);

        let (outbox_cleaned, inbox_cleaned) = mgr.clean_expired();
        assert_eq!(outbox_cleaned, 0);
        assert_eq!(inbox_cleaned, 1);
        assert!(mgr.inbox().is_empty());
    }

    #[test]
    fn test_comm_report() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = AgentCommManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        mgr.send(AgentMessage::new_direct("a", "b", "msg1"))
            .unwrap();
        mgr.send(AgentMessage::new_broadcast("a", "msg2").with_priority(MessagePriority::High))
            .unwrap();

        let report = mgr.generate_report();
        assert_eq!(report.total_sent, 2);
        assert!(report.by_priority.contains_key("normal"));
        assert!(report.by_channel.contains_key("direct"));
    }

    #[test]
    fn test_state_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = AgentCommManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");
        mgr.send(AgentMessage::new_direct("a", "b", "hello"))
            .unwrap();
        mgr.subscribe(ChannelType::Topic, Some("test"));
        mgr.save_state().unwrap();

        let mut mgr2 = AgentCommManager::new(dir.path().to_path_buf());
        mgr2.load_state().unwrap();
        assert_eq!(mgr2.outbox().len(), 1);
        assert_eq!(mgr2.subscriptions().len(), 1);
        assert!(mgr2.profile().is_some());
    }
}
