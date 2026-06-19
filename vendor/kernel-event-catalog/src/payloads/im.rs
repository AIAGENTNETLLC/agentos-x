//! IM 跨产品事实事件载荷。
//!
//! **边界铁律**：
//! - 只放「过去式事实」——消息已写入 outbox，不含正文内容。
//! - agent 凭 `message_id` 调用 im.message API 按需回读完整内容；正文不进事件总线。
//! - actor/principal 一律用统一 principal_id（`human:<uuid>` / `agent:<uuid>`），
//!   禁止裸用户名、IM 内部 user_id 直接出现在 actor 字段。

use crate::{EventPayload, EventType};

/// `im.conversation.message.created` 事件载荷 — 会话消息已创建（AtLeastOnce）。
///
/// IM 服务在消息写入 outbox 的同一事务内发布此事件。
/// **这是 agent 的一等 Trigger**：消息产出即总线事实，agent 凭此触发 REASONING，
/// 不靠 WS 推送（WS 是展示层快速通知，总线是 agent 主动感知驱动层）。
///
/// agent 收到此事件后凭 `message_id` 回调 `im.message` API 读取完整内容；
/// `snippet` 只是触发上下文，不是正文，不作业务依据。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ConversationMessageCreatedPayload {
    /// 消息 id（UUID v4，幂等键；凭此回读完整消息）
    pub message_id: String,
    /// 会话 id（UUID v4）
    pub conversation_id: String,
    /// 发送方 principal_id，格式 `human:<uuid>` 或 `agent:<uuid>`
    pub sender_principal_id: String,
    /// 会话所有成员 principal_id 列表（含发送方；agent 据此判断是否与自己相关）
    pub member_principal_ids: Vec<String>,
    /// 消息创建时间（UTC）
    pub created_at: chrono::DateTime<chrono::Utc>,
    /// 消息内容摘要（可选，前 128 字；完整内容从 im.message API 按需读，不进事件）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
}

impl EventPayload for ConversationMessageCreatedPayload {
    fn event_type() -> EventType {
        EventType::ConversationMessageCreated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed_time() -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339("2026-06-08T00:00:00Z")
            .unwrap()
            .into()
    }

    #[test]
    fn roundtrip_with_snippet() {
        let p = ConversationMessageCreatedPayload {
            message_id: "00000000-0000-0000-0000-000000000001".into(),
            conversation_id: "00000000-0000-0000-0000-000000000002".into(),
            sender_principal_id: "human:00000000-0000-0000-0000-000000000003".into(),
            member_principal_ids: vec![
                "human:00000000-0000-0000-0000-000000000003".into(),
                "agent:00000000-0000-0000-0000-000000000004".into(),
            ],
            created_at: fixed_time(),
            snippet: Some("你好，帮我查一下...".into()),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: ConversationMessageCreatedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.message_id, p2.message_id);
        assert_eq!(p.conversation_id, p2.conversation_id);
        assert_eq!(p.sender_principal_id, p2.sender_principal_id);
        assert_eq!(p.member_principal_ids.len(), 2);
        assert_eq!(p2.snippet.as_deref(), Some("你好，帮我查一下..."));
        assert_eq!(
            ConversationMessageCreatedPayload::event_type(),
            EventType::ConversationMessageCreated
        );
        // sender 必须是 principal_id 格式
        assert!(p.sender_principal_id.contains(':'));
    }

    #[test]
    fn roundtrip_without_snippet() {
        let p = ConversationMessageCreatedPayload {
            message_id: "00000000-0000-0000-0000-000000000010".into(),
            conversation_id: "00000000-0000-0000-0000-000000000011".into(),
            sender_principal_id: "agent:00000000-0000-0000-0000-000000000012".into(),
            member_principal_ids: vec!["agent:00000000-0000-0000-0000-000000000012".into()],
            created_at: fixed_time(),
            snippet: None,
        };
        let json = serde_json::to_string(&p).unwrap();
        // snippet 应被 skip_serializing_if 排除
        assert!(!json.contains("snippet"));
        let p2: ConversationMessageCreatedPayload = serde_json::from_str(&json).unwrap();
        assert!(p2.snippet.is_none());
    }
}
