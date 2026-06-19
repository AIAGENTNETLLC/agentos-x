use crate::{EventPayload, EventType};

// ── EnterpriseCrossProductReceiptRecorded ─────────────────────────────────────

/// 跨产品执行收据写入事件。
///
/// 字段来自 `EventType::EnterpriseCrossProductReceiptRecorded.code()` 对应的 outbox 写入：
/// `{ "receipt": cross_product_receipt }`
/// 这里提取核心字段，扩展信息保留在 `metadata`。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EnterpriseCrossProductReceiptRecordedPayload {
    /// 收据唯一 ID（enterprise_cross_product_receipts.id）。
    pub receipt_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 操作类型（如 "deploy"、"capability.invoke"）。
    pub action: String,
    /// 资源类型（如 "deployment_plan"、"agent_credential"）。
    pub resource_type: String,
    /// 资源 ID。
    pub resource_id: String,
    /// 执行状态（completed / failed / blocked）。
    pub status: String,
    /// 错误码（可选）。
    #[serde(default)]
    pub error_code: Option<String>,
    /// 记录时间。
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for EnterpriseCrossProductReceiptRecordedPayload {
    fn event_type() -> EventType {
        EventType::EnterpriseCrossProductReceiptRecorded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cross_product_receipt_roundtrip() {
        let p = EnterpriseCrossProductReceiptRecordedPayload {
            receipt_id: "rcpt-1".into(),
            organization_id: "org-1".into(),
            action: "deploy".into(),
            resource_type: "deployment_plan".into(),
            resource_id: "plan-1".into(),
            status: "completed".into(),
            error_code: None,
            created_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: EnterpriseCrossProductReceiptRecordedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.receipt_id, p2.receipt_id);
        assert_eq!(
            EnterpriseCrossProductReceiptRecordedPayload::event_type(),
            EventType::EnterpriseCrossProductReceiptRecorded
        );
    }
}
