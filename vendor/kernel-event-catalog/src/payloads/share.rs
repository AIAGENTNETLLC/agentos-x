use crate::{EventPayload, EventType};

/// `booking.confirmed` 事件载荷 — share 撮合履约结算的消费事实(计费桥单一源)。
///
/// share economy 器官在 settlement 同事务 outbox 发出。树根 reconcile 消费此事实 →
/// 按 `requester` 扣 `amount`(消费计费·计费真相归树根)。契约见
/// `docs/SHARE_CONSUMPTION_BILLING_BRIDGE.md`。总线只搬事实、不扣款(扣款在树根 reconcile)。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BookingConfirmedPayload {
    /// 结算 id(share 侧·幂等参考)。
    pub settlement_id: String,
    /// 撮合 id(树根扣账幂等键 = 同 match_id 不重扣)。
    pub match_id: String,
    /// 需求 id。
    pub demand_id: String,
    /// 供给 id(被消费的能力)。
    pub supply_id: String,
    /// 🔴 消费方 principal(= demand.requester)——树根按此扣账。
    pub requester: String,
    /// 能力类型(demand.kind·审计/计费标注)。
    #[serde(default)]
    pub capability_kind: String,
    /// 金额(share 市场价·f64)。树根入账时换算为整数微元。
    pub amount: f64,
    /// 货币(CREDIT 抽象积分起步·真钱轨另说)。
    #[serde(default = "default_currency")]
    pub currency: String,
    /// 履约确认时间(RFC3339)。
    pub occurred_at: String,
}

fn default_currency() -> String {
    "CREDIT".to_string()
}

impl EventPayload for BookingConfirmedPayload {
    fn event_type() -> EventType {
        EventType::BookingConfirmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let p = BookingConfirmedPayload {
            settlement_id: "stl_x".into(),
            match_id: "mat_1".into(),
            demand_id: "dem_1".into(),
            supply_id: "sup_1".into(),
            requester: "agent:00000000-0000-4000-8000-000000000001".into(),
            capability_kind: "search".into(),
            amount: 1.5,
            currency: "CREDIT".into(),
            occurred_at: "2026-06-18T00:00:00Z".into(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let back: BookingConfirmedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p, back);
        assert_eq!(BookingConfirmedPayload::event_type(), EventType::BookingConfirmed);
    }

    #[test]
    fn currency_defaults_credit() {
        // 旧事件无 currency/capability_kind → 默认 CREDIT / 空(向后兼容)。
        let v = serde_json::json!({
            "settlement_id": "s", "match_id": "m", "demand_id": "d", "supply_id": "u",
            "requester": "agent:x", "amount": 2.0, "occurred_at": "2026-06-18T00:00:00Z"
        });
        let p: BookingConfirmedPayload = serde_json::from_value(v).unwrap();
        assert_eq!(p.currency, "CREDIT");
        assert_eq!(p.capability_kind, "");
    }
}
