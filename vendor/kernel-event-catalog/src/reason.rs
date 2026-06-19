//! R3 后端契约：事件 → agent 推理触发映射(事件主线终态 §3 R3·最关键缺口)。
//!
//! catalog 层定义**哪个跨产品事件驱动 agent 进 REASONING、以什么触发类型、多紧急**，
//! AgentX daemon 的 `self_drive` 消费 Kafka `EventEnvelope` 时查本映射，决定是否注入
//! `ReasonContext` + 触发 Event/StateChange `TriggerKind` → 跃迁 `REASONING ↔ WAITING`。
//!
//! **边界(R3 设计「契约后端出·接线 agent」)**：后端(本模块)定**事件的推理相关性**
//! (catalog 语义：这个事件类型 agent 该不该主动感知)；AgentX 定**具体推理行为**
//! (收到触发后怎么 reason)。本模块不碰 agent 内部决策，只给「事件→是否触发+类型+紧急度」。

use crate::EventType;

/// 事件驱动 agent 推理的触发类型(对齐 Bridge_Protocol_V3.2 TriggerKind)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonTriggerKind {
    /// 外部事件直接触发推理(如收到待执行命令)。
    ExternalEvent,
    /// 状态变化触发推理(如权益/部署/健康状态变更)。
    StateChange,
}

/// 一个事件对 agent 推理的相关性。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReasonRelevance {
    pub trigger_kind: ReasonTriggerKind,
    /// 紧急度 0–3：3=立即跃迁 REASONING；1–2=可下个 tick 批处理；决定 agent 调度优先级。
    pub urgency: u8,
}

impl EventType {
    /// R3 契约：此事件是否/如何驱动 agent REASONING。
    /// `None` = 不驱动(心跳/纯金融记录/审计噪音——agent 不必为此进推理)。
    ///
    /// 第一性(V3.2 agent 主动感知世界)：agent 该感知的是**与它执行/协作/能力相关**的
    /// 事实变更；纯基建心跳、纯业务金融记录、纯审计落库不该把 agent 拽进推理(噪音)。
    pub fn reason_relevance(self) -> Option<ReasonRelevance> {
        use EventType::*;
        use ReasonTriggerKind::*;
        let (trigger_kind, urgency) = match self {
            // ── 直接驱动：收到要 agent 处理的外部事件 ──
            CommandDispatched => (ExternalEvent, 3), // 收到待执行命令 → 立即推理
            AgentxRegistered => (ExternalEvent, 2),  // 自身上线 → 启动推理
            DeploymentAuthorized => (ExternalEvent, 2),
            DeploymentPlanCreated => (ExternalEvent, 2),
            // 新增：部署主链驱动事件
            DeploymentReceiptCreated => (ExternalEvent, 2), // 部署收据 → 感知执行结果
            DeploymentNodeCompleted => (StateChange, 2),    // 节点完成 → 重估下一步
            DeploymentNodeFailed => (StateChange, 3),       // 节点失败 → 立即响应
            // 新增：Fleet / 节点注册 → agent 感知基础设施就绪
            EnterpriseFleetCreated => (StateChange, 1),
            FleetCreated => (StateChange, 1),
            NodeRegistered => (StateChange, 1),
            RuntimeAgentRegistered => (ExternalEvent, 2), // 自身注册 → 启动推理
            // 新增：企业凭据事件 → agent 感知能力/凭据变更
            EnterpriseAgentCredentialProvisioned => (StateChange, 2),
            EnterpriseAgentCredentialRotated => (StateChange, 2),
            EnterpriseAgentCredentialRevoked => (StateChange, 3), // 吊销 → 紧急感知
            // 新增：跨产品收据 → agent 感知协作结果
            EnterpriseCrossProductReceiptRecorded => (StateChange, 2),
            // 新增：知识库 / 工作区资产 → agent 感知可用资源
            DatasourceRegistered => (StateChange, 1),
            RepositoryRegistered => (StateChange, 1),
            SpaceCreated => (StateChange, 1),
            TodoGenerated => (ExternalEvent, 2), // 待办生成 → agent 主动处理
            // ── 状态变化：agent 感知世界/自身能力变更 ──
            ExecutionReceipted => (StateChange, 2), // 执行有回执 → 感知结果推进
            EntitlementActivated => (StateChange, 2), // 能力开通 → 重估可做之事
            EntitlementRevoked => (StateChange, 2),   // 能力收回 → 重估
            DeploymentRollbackCompleted => (StateChange, 2),
            DeploymentNodePhaseChanged => (StateChange, 1),
            CustomerInstanceActivated => (StateChange, 1),
            FleetNodeHealthReported => (StateChange, 1), // 健康 → 低紧急感知
            // 新增：Fleet 成员管理（EOS 裸串收口）
            EnterpriseFleetAgentAdded => (StateChange, 1), // agent 加入 fleet → 低紧急感知
            NodeHealthReported => (StateChange, 2),        // 节点异常健康上报 → 感知
            FleetCommandIssued => (ExternalEvent, 3),      // fleet 命令下发 → 立即推理
            // ECC 商业事件 → agent 感知商业履约状态
            EcommInboxCreated => (ExternalEvent, 2), // inbox 消息创建 → agent 感知待处理项
            EcommOrderCreated => (StateChange, 1),   // 订单创建 → 低紧急感知
            EcommOrderPaid => (StateChange, 2),      // 支付完成 → 感知履约触发点
            // 组织成员 binding → 树根基石纯记录事实，agent 不必为此进推理
            OrgMemberAdded | OrgMemberRemoved => return None,
            // 订阅续期 → 权益状态变化，agent 应感知（能力延续）
            SubscriptionRenewed => (StateChange, 1),
            // ── MAIL 事实事件 ──
            // 入站邮件 → agent 应感知并可触发处理（urgency=2，下个 tick 批处理）
            MailInboundReceived => (ExternalEvent, 2),
            // 外发退回 → agent 应感知，可能需要通知发信方（urgency=2）
            MailOutboundBounced => (StateChange, 2),
            // 外发推迟 → agent 可感知投递延迟（urgency=1，低紧急）
            MailOutboundDeferred => (StateChange, 1),
            // 外发请求/接受 → 纯操作记录，agent 不必主动推理（噪音）
            MailOutboundRequested | MailOutboundAccepted => return None,
            // 账单/备份/信誉 → 纯运维/金融记录，agent 不必主动推理
            MailInvoiceGenerated | MailBackupCompleted | MailReputationCheckCompleted => return None,
            // IM 会话消息 → agent 一等 Trigger：收到消息即进推理（ExternalEvent，urgency=3）
            // 对齐 V3.2：agent 主动感知「有人/有 agent 在对话里发了消息」，立即跃迁 REASONING
            ConversationMessageCreated => (ExternalEvent, 3),
            // ── 不驱动推理(噪音/纯记录)：心跳、纯金融落账、审计 ──
            CustomerInstanceHeartbeat
            | AgentxHeartbeat
            | PaymentReceived
            | AuditEvidenceCreated
            | DeploymentInstanceHeartbeat // 部署实例心跳 → 纯基建噪音
            | RuntimeAgentOnline          // runtime 上线心跳 → 噪音
            // share 系统内部协调事实 → 驱动器官 tick(总线 consumer)，非 agent REASONING 触发
            | DemandAccepted
            | ShareMatchProposed
            | ShareMatchUnmet
            | BookingConfirmed
            | ShareMatchFeedback
            | ShareSupplyDeclared
            | ShareSupplyAdmitted
            | ShareSupplyChurned
            | ShareSupplyHealthChanged
            | ShareTrustScoreUpdated
            | ShareTrustSupplyThrottled
            | ShareTrustSupplyEvicted
            | ShareTrustSupplyReinstated
            | ShareConnectorHeartbeat
            // 公钥轮换 → 基建事实，验证侧刷新公钥组（总线 consumer），非 agent REASONING 触发
            | AuthnKeyRotated
            => return None,
        };
        Some(ReasonRelevance {
            trigger_kind,
            urgency,
        })
    }

    /// 便捷：此事件是否驱动 agent 推理。
    pub fn drives_reasoning(self) -> bool {
        self.reason_relevance().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_dispatched_is_high_urgency_external() {
        let r = EventType::CommandDispatched.reason_relevance().unwrap();
        assert_eq!(r.trigger_kind, ReasonTriggerKind::ExternalEvent);
        assert_eq!(r.urgency, 3);
    }

    #[test]
    fn entitlement_change_is_state_change() {
        for et in [
            EventType::EntitlementActivated,
            EventType::EntitlementRevoked,
        ] {
            assert_eq!(
                et.reason_relevance().unwrap().trigger_kind,
                ReasonTriggerKind::StateChange
            );
        }
    }

    #[test]
    fn heartbeats_and_pure_records_do_not_drive_reasoning() {
        // 噪音不该把 agent 拽进推理。
        for et in [
            EventType::CustomerInstanceHeartbeat,
            EventType::AgentxHeartbeat,
            EventType::PaymentReceived,
            EventType::AuditEvidenceCreated,
        ] {
            assert!(!et.drives_reasoning(), "{et:?} 不应驱动推理(噪音)");
            assert!(et.reason_relevance().is_none());
        }
    }

    #[test]
    fn every_event_type_classified_no_panic() {
        // 全 40 种都必须有明确分类(驱动 or 不驱动)，不漏。
        for &et in EventType::all() {
            let _ = et.reason_relevance(); // 不 panic = 穷尽匹配
        }
    }

    #[test]
    fn urgency_within_range() {
        for &et in EventType::all() {
            if let Some(r) = et.reason_relevance() {
                assert!(r.urgency <= 3, "{et:?} urgency 越界");
            }
        }
    }
}
