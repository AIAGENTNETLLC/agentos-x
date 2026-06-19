/// All event types in the AgentNet V2 event catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum EventType {
    EntitlementActivated,
    DeploymentAuthorized,
    CustomerInstanceActivated,
    CustomerInstanceHeartbeat,
    AgentxRegistered,
    AgentxHeartbeat,
    CommandDispatched,
    ExecutionReceipted,
    AuditEvidenceCreated,
    PaymentReceived,
    EntitlementRevoked,
    FleetNodeHealthReported,
    DeploymentPlanCreated,
    DeploymentNodePhaseChanged,
    DeploymentRollbackCompleted,

    // 部署主链事件 —— EOS 生产者 → IM/消费方路由
    /// 部署实例心跳（在线持续更新）
    DeploymentInstanceHeartbeat,
    /// 部署收据创建（节点执行结果写回）
    DeploymentReceiptCreated,
    /// 部署节点执行完成
    DeploymentNodeCompleted,
    /// 部署节点执行失败
    DeploymentNodeFailed,

    // Fleet / 节点注册链 —— EOS 生产者 → IM/消费方路由
    /// 企业 Fleet 创建（EOS 记录完整组织维度）
    EnterpriseFleetCreated,
    /// 客户 Fleet 创建（安装时写入）
    FleetCreated,
    /// 节点在 Fleet 下完成注册
    NodeRegistered,

    // Runtime agent 上线链
    /// Runtime agent 首次注册成功
    RuntimeAgentRegistered,
    /// Runtime agent 心跳 / 上线
    RuntimeAgentOnline,

    // 企业 Agent 凭据生命周期 —— 对应 IM 审计卡片
    /// Agent 凭据签发
    EnterpriseAgentCredentialProvisioned,
    /// Agent 凭据轮换
    EnterpriseAgentCredentialRotated,
    /// Agent 凭据吊销
    EnterpriseAgentCredentialRevoked,

    // 跨产品收据 —— IM 消费路由
    /// 跨产品执行收据写入
    EnterpriseCrossProductReceiptRecorded,

    // 知识库 / 工作区资产注册链
    /// 数据源注册
    DatasourceRegistered,
    /// 代码仓注册
    RepositoryRegistered,
    /// 工作区空间创建
    SpaceCreated,
    /// 待办项自动生成（审批/工作流驱动）
    TodoGenerated,

    // Fleet 成员管理事件（EOS 裸串收口 → catalog）
    /// Agent 加入企业 Fleet（enterprise_fleet_agents 写入后发出）
    EnterpriseFleetAgentAdded,
    /// 节点健康上报（指纹异常路径，区别于 fleet.node.health_reported 正常路径）
    NodeHealthReported,
    /// Fleet 命令下发（fleet_command 写入后立即广播）
    FleetCommandIssued,

    // ECC 商业事件 —— ECC 生产者 → catalog 路由
    /// ECC inbox 消息创建（kernel-inbox 写出 outbox 时携带）
    EcommInboxCreated,
    /// ECC 订单创建
    EcommOrderCreated,
    /// ECC 订单支付完成
    EcommOrderPaid,

    // 组织成员 binding 事件 —— EOS 生产者 → 树根 reconcile 消费
    /// human principal 加入组织（EOS 写入成员关系后发布）
    OrgMemberAdded,
    /// human principal 从组织移除
    OrgMemberRemoved,

    // 订阅续期事件 —— ECC 生产者 → 树根 reconcile 消费（延长 entitlement expires_at）
    /// 订阅续期成功（Stripe webhook subscription.updated / invoice.paid 触发）
    SubscriptionRenewed,

    // IM 会话消息事件 —— IM 服务生产者 → catalog 路由（agent 一等 Trigger）
    /// 会话消息已创建（事实：消息已写入 IM outbox；agent 凭 message_id 回读完整内容）
    ConversationMessageCreated,

    // MAIL 跨产品事实事件 —— IM MAIL 服务生产者 → catalog 路由
    // 铁律：send email 是 MAIL API 命令，不上总线；只有事实结果经同事务 outbox 上主干。
    /// 外发邮件请求已写入队列（事实：请求已登记，尚未投递）
    MailOutboundRequested,
    /// 外发邮件已被投递提供商接受（事实：邮件已离开 AgentNet 边界）
    MailOutboundAccepted,
    /// 外发邮件投递被推迟（临时失败，等待重试）
    MailOutboundDeferred,
    /// 外发邮件被永久退回（bounce，具有审计意义）
    MailOutboundBounced,
    /// 收到一封入站邮件（已写入 inbox）
    MailInboundReceived,
    /// 邮件账单已生成（金融审计，ExactlyOnce）
    MailInvoiceGenerated,
    /// 邮件数据备份完成（运维记录）
    MailBackupCompleted,
    /// 域名/IP 信誉检查完成（幂等健康报告）
    MailReputationCheckCompleted,
    // ── share 能力经济系统内部协调事实（器官 tick 信号·非 agent 推理触发）──
    /// 居民需求已归一化入需求池（需求接纳 → 撮合内核）
    DemandAccepted,
    /// 撮合内核已为需求拟定供给组合方案（撮合 → 履约编排）
    ShareMatchProposed,
    /// 撮合内核找不到可行供给（需求留池/告警）
    ShareMatchUnmet,
    /// 履约完成、组合方案兑现（履约/经济 → 树根 reconcile / 学习）
    BookingConfirmed,
    /// 满意度/结果回灌（→ 学习飞轮更新撮合/排序/定价/信任参数）
    ShareMatchFeedback,
    /// 供给/连接器自注册声明能力（供给登记）
    ShareSupplyDeclared,
    /// 供给经备案准入活供给池（供给登记自动准入）
    ShareSupplyAdmitted,
    /// 供给因死/坏被自动淘汰出池（供给登记 churn）
    ShareSupplyChurned,
    /// 供给健康状态变更（健康探测回路 → 撮合可见性）
    ShareSupplyHealthChanged,
    /// 供给信誉分更新（信任器官 → 撮合排序/曝光）
    ShareTrustScoreUpdated,
    /// 供给被信任器官降档限流（band 下行·曝光额度收缩）
    ShareTrustSupplyThrottled,
    /// 供给因欺诈/恶劣记录被自动逐出曝光池（quota=0·撮合不可见）
    ShareTrustSupplyEvicted,
    /// 供给经表现/申诉回灌恢复准入（从 evicted/suspect 回到可曝光档）
    ShareTrustSupplyReinstated,
    /// 连接器心跳（供给存活信号）
    ShareConnectorHeartbeat,

    // ── 统一密钥派生 2.0.2 · 公钥轮换事实（树根派生签发 → 各验证侧刷新公钥组）──
    /// 派生密钥轮换：发布新 key_id + 新公钥，旧密钥进 grace 窗。
    /// 订阅方刷新本地 current+grace 公钥组（payload 见 UNIFIED_KEY_DERIVATION_CONTRACTS.md §四）。
    AuthnKeyRotated,
}

impl EventType {
    /// Returns the canonical dot-separated event code, e.g. `"entitlement.activated"`.
    pub fn code(self) -> &'static str {
        match self {
            EventType::EntitlementActivated => "entitlement.activated",
            EventType::DeploymentAuthorized => "deployment.authorized",
            EventType::CustomerInstanceActivated => "customer_instance.activated",
            EventType::CustomerInstanceHeartbeat => "customer_instance.heartbeat",
            EventType::AgentxRegistered => "agentx.registered",
            EventType::AgentxHeartbeat => "agentx.heartbeat",
            EventType::CommandDispatched => "command.dispatched",
            EventType::ExecutionReceipted => "execution.receipted",
            EventType::AuditEvidenceCreated => "audit.evidence.created",
            EventType::PaymentReceived => "payment.received",
            EventType::EntitlementRevoked => "entitlement.revoked",
            EventType::FleetNodeHealthReported => "fleet.node.health_reported",
            EventType::DeploymentPlanCreated => "deployment.plan.created",
            EventType::DeploymentNodePhaseChanged => "deployment.node.phase_changed",
            EventType::DeploymentRollbackCompleted => "deployment.rollback.completed",
            // 新增：部署主链
            EventType::DeploymentInstanceHeartbeat => "deployment.instance.heartbeat",
            EventType::DeploymentReceiptCreated => "deployment.receipt.created",
            EventType::DeploymentNodeCompleted => "deployment.node.completed",
            EventType::DeploymentNodeFailed => "deployment.node.failed",
            // 新增：Fleet / 节点注册链
            EventType::EnterpriseFleetCreated => "enterprise.fleet.created",
            EventType::FleetCreated => "fleet.created",
            EventType::NodeRegistered => "node.registered",
            // 新增：Runtime agent
            EventType::RuntimeAgentRegistered => "runtime.agent.registered",
            EventType::RuntimeAgentOnline => "runtime.agent.online",
            // 新增：企业 Agent 凭据
            EventType::EnterpriseAgentCredentialProvisioned => {
                "enterprise.agent_credential.provisioned"
            }
            EventType::EnterpriseAgentCredentialRotated => "enterprise.agent_credential.rotated",
            EventType::EnterpriseAgentCredentialRevoked => "enterprise.agent_credential.revoked",
            // 新增：跨产品收据
            EventType::EnterpriseCrossProductReceiptRecorded => {
                "enterprise.cross_product_receipt.recorded"
            }
            // 新增：知识库 / 工作区资产
            EventType::DatasourceRegistered => "datasource.registered",
            EventType::RepositoryRegistered => "repository.registered",
            EventType::SpaceCreated => "space.created",
            EventType::TodoGenerated => "todo.generated",
            // 新增：Fleet 成员管理（EOS 裸串收口）
            EventType::EnterpriseFleetAgentAdded => "enterprise.fleet.agent_added",
            EventType::NodeHealthReported => "node.health_reported",
            EventType::FleetCommandIssued => "fleet.command.issued",
            // ECC 商业事件
            EventType::EcommInboxCreated => "ecomm.inbox.created",
            EventType::EcommOrderCreated => "ecomm.order.created",
            EventType::EcommOrderPaid => "ecomm.order.paid",
            // 组织成员 binding
            EventType::OrgMemberAdded => "org.member.added",
            EventType::OrgMemberRemoved => "org.member.removed",
            // 订阅续期
            EventType::SubscriptionRenewed => "subscription.renewed",
            // IM 会话消息
            EventType::ConversationMessageCreated => "im.conversation.message.created",
            // MAIL 跨产品事实事件
            EventType::MailOutboundRequested => "mail.outbound.requested",
            EventType::MailOutboundAccepted => "mail.outbound.accepted",
            EventType::MailOutboundDeferred => "mail.outbound.deferred",
            EventType::MailOutboundBounced => "mail.outbound.bounced",
            EventType::MailInboundReceived => "mail.inbound.received",
            EventType::MailInvoiceGenerated => "mail.invoice.generated",
            EventType::MailBackupCompleted => "mail.backup.completed",
            EventType::MailReputationCheckCompleted => "mail.reputation.check_completed",
            EventType::DemandAccepted => "demand.accepted",
            EventType::ShareMatchProposed => "share.match.proposed",
            EventType::ShareMatchUnmet => "share.match.unmet",
            EventType::BookingConfirmed => "booking.confirmed",
            EventType::ShareMatchFeedback => "share.match.feedback",
            EventType::ShareSupplyDeclared => "share.supply.declared",
            EventType::ShareSupplyAdmitted => "share.supply.admitted",
            EventType::ShareSupplyChurned => "share.supply.churned",
            EventType::ShareSupplyHealthChanged => "share.supply.health_changed",
            EventType::ShareTrustScoreUpdated => "share.trust.score_updated",
            EventType::ShareTrustSupplyThrottled => "share.trust.supply_throttled",
            EventType::ShareTrustSupplyEvicted => "share.trust.supply_evicted",
            EventType::ShareTrustSupplyReinstated => "share.trust.supply_reinstated",
            EventType::ShareConnectorHeartbeat => "share.connector.heartbeat",
            EventType::AuthnKeyRotated => "authn.key.rotated",
        }
    }

    /// Parses an event type from its dot-separated code.
    pub fn from_code(s: &str) -> Option<Self> {
        match s {
            "entitlement.activated" => Some(EventType::EntitlementActivated),
            "deployment.authorized" => Some(EventType::DeploymentAuthorized),
            "customer_instance.activated" => Some(EventType::CustomerInstanceActivated),
            "customer_instance.heartbeat" => Some(EventType::CustomerInstanceHeartbeat),
            "agentx.registered" => Some(EventType::AgentxRegistered),
            "agentx.heartbeat" => Some(EventType::AgentxHeartbeat),
            "command.dispatched" => Some(EventType::CommandDispatched),
            "execution.receipted" => Some(EventType::ExecutionReceipted),
            "audit.evidence.created" => Some(EventType::AuditEvidenceCreated),
            "payment.received" => Some(EventType::PaymentReceived),
            "entitlement.revoked" => Some(EventType::EntitlementRevoked),
            "fleet.node.health_reported" => Some(EventType::FleetNodeHealthReported),
            "deployment.plan.created" => Some(EventType::DeploymentPlanCreated),
            "deployment.node.phase_changed" => Some(EventType::DeploymentNodePhaseChanged),
            "deployment.rollback.completed" => Some(EventType::DeploymentRollbackCompleted),
            // 新增：部署主链
            "deployment.instance.heartbeat" => Some(EventType::DeploymentInstanceHeartbeat),
            "deployment.receipt.created" => Some(EventType::DeploymentReceiptCreated),
            "deployment.node.completed" => Some(EventType::DeploymentNodeCompleted),
            "deployment.node.failed" => Some(EventType::DeploymentNodeFailed),
            // 新增：Fleet / 节点注册链
            "enterprise.fleet.created" => Some(EventType::EnterpriseFleetCreated),
            "fleet.created" => Some(EventType::FleetCreated),
            "node.registered" => Some(EventType::NodeRegistered),
            // 新增：Runtime agent
            "runtime.agent.registered" => Some(EventType::RuntimeAgentRegistered),
            "runtime.agent.online" => Some(EventType::RuntimeAgentOnline),
            // 新增：企业 Agent 凭据
            "enterprise.agent_credential.provisioned" => {
                Some(EventType::EnterpriseAgentCredentialProvisioned)
            }
            "enterprise.agent_credential.rotated" => {
                Some(EventType::EnterpriseAgentCredentialRotated)
            }
            "enterprise.agent_credential.revoked" => {
                Some(EventType::EnterpriseAgentCredentialRevoked)
            }
            // 新增：跨产品收据
            "enterprise.cross_product_receipt.recorded" => {
                Some(EventType::EnterpriseCrossProductReceiptRecorded)
            }
            // 新增：知识库 / 工作区资产
            "datasource.registered" => Some(EventType::DatasourceRegistered),
            "repository.registered" => Some(EventType::RepositoryRegistered),
            "space.created" => Some(EventType::SpaceCreated),
            "todo.generated" => Some(EventType::TodoGenerated),
            // 新增：Fleet 成员管理（EOS 裸串收口）
            "enterprise.fleet.agent_added" => Some(EventType::EnterpriseFleetAgentAdded),
            "node.health_reported" => Some(EventType::NodeHealthReported),
            "fleet.command.issued" => Some(EventType::FleetCommandIssued),
            // ECC 商业事件
            "ecomm.inbox.created" => Some(EventType::EcommInboxCreated),
            "ecomm.order.created" => Some(EventType::EcommOrderCreated),
            "ecomm.order.paid" => Some(EventType::EcommOrderPaid),
            // 组织成员 binding
            "org.member.added" => Some(EventType::OrgMemberAdded),
            "org.member.removed" => Some(EventType::OrgMemberRemoved),
            // 订阅续期
            "subscription.renewed" => Some(EventType::SubscriptionRenewed),
            // IM 会话消息
            "im.conversation.message.created" => Some(EventType::ConversationMessageCreated),
            // MAIL 跨产品事实事件
            "mail.outbound.requested" => Some(EventType::MailOutboundRequested),
            "mail.outbound.accepted" => Some(EventType::MailOutboundAccepted),
            "mail.outbound.deferred" => Some(EventType::MailOutboundDeferred),
            "mail.outbound.bounced" => Some(EventType::MailOutboundBounced),
            "mail.inbound.received" => Some(EventType::MailInboundReceived),
            "mail.invoice.generated" => Some(EventType::MailInvoiceGenerated),
            "mail.backup.completed" => Some(EventType::MailBackupCompleted),
            "mail.reputation.check_completed" => Some(EventType::MailReputationCheckCompleted),
            "demand.accepted" => Some(EventType::DemandAccepted),
            "share.match.proposed" => Some(EventType::ShareMatchProposed),
            "share.match.unmet" => Some(EventType::ShareMatchUnmet),
            "booking.confirmed" => Some(EventType::BookingConfirmed),
            "share.match.feedback" => Some(EventType::ShareMatchFeedback),
            "share.supply.declared" => Some(EventType::ShareSupplyDeclared),
            "share.supply.admitted" => Some(EventType::ShareSupplyAdmitted),
            "share.supply.churned" => Some(EventType::ShareSupplyChurned),
            "share.supply.health_changed" => Some(EventType::ShareSupplyHealthChanged),
            "share.trust.score_updated" => Some(EventType::ShareTrustScoreUpdated),
            "share.trust.supply_throttled" => Some(EventType::ShareTrustSupplyThrottled),
            "share.trust.supply_evicted" => Some(EventType::ShareTrustSupplyEvicted),
            "share.trust.supply_reinstated" => Some(EventType::ShareTrustSupplyReinstated),
            "share.connector.heartbeat" => Some(EventType::ShareConnectorHeartbeat),
            "authn.key.rotated" => Some(EventType::AuthnKeyRotated),
            _ => None,
        }
    }

    /// Returns the default [`crate::envelope::RetrySemantics`] for this event type.
    pub fn retry_semantics(self) -> crate::envelope::RetrySemantics {
        use crate::envelope::RetrySemantics::*;
        use EventType::*;
        match self {
            // 金融 / 契约语义 → 精确一次（通过事务性 outbox）
            PaymentReceived
            | EntitlementActivated
            | EntitlementRevoked
            | DeploymentAuthorized
            | CustomerInstanceActivated
            | AuditEvidenceCreated
            | ExecutionReceipted
            | DeploymentPlanCreated
            | DeploymentRollbackCompleted
            // 部署收据 / 完成 / 失败 → 契约级，精确一次
            | DeploymentReceiptCreated
            | DeploymentNodeCompleted
            | DeploymentNodeFailed
            // 企业 Agent 凭据生命周期 → 安全合规，精确一次
            | EnterpriseAgentCredentialProvisioned
            | EnterpriseAgentCredentialRotated
            | EnterpriseAgentCredentialRevoked
            // 跨产品收据 → 精确一次
            | EnterpriseCrossProductReceiptRecorded
            // 注册事件（幂等，但一次性写入，不允许重复副作用）→ 精确一次
            | EnterpriseFleetCreated
            | FleetCreated
            | NodeRegistered
            | RuntimeAgentRegistered
            | DatasourceRegistered
            | RepositoryRegistered
            | SpaceCreated
            | TodoGenerated => ExactlyOnceViaOutbox,

            // Fleet 成员管理 → 精确一次（写入后即事实，副作用不可重复）
            EnterpriseFleetAgentAdded => ExactlyOnceViaOutbox,

            // ECC 商业事件 → 精确一次（订单/支付/inbox 写入即事实）
            EcommInboxCreated | EcommOrderCreated | EcommOrderPaid => ExactlyOnceViaOutbox,

            // 组织成员 binding → 精确一次（写入即事实，副作用不可重复）
            OrgMemberAdded | OrgMemberRemoved => ExactlyOnceViaOutbox,

            // 订阅续期 → 精确一次（续期写入 entitlement 不允许重复）
            SubscriptionRenewed => ExactlyOnceViaOutbox,

            // MAIL 事实事件
            // 发信请求/接受/推迟/退回/收信/账单 → 精确一次（事实留痕，副作用不可重复）
            MailOutboundRequested
            | MailOutboundAccepted
            | MailOutboundDeferred
            | MailOutboundBounced
            | MailInboundReceived
            | MailInvoiceGenerated
            | MailBackupCompleted => ExactlyOnceViaOutbox,

            // 信誉检查 → 至少一次（幂等健康报告，重复到达正常态）
            MailReputationCheckCompleted => AtLeastOnce,

            // IM 会话消息 → 至少一次（agent 消费幂等，重复到达可去重）
            ConversationMessageCreated => AtLeastOnce,

            // 命令派发 → 最多一次（避免重复执行）
            CommandDispatched | FleetCommandIssued => AtMostOnce,

            // 心跳 / 健康上报 / 阶段变更 → 至少一次
            CustomerInstanceHeartbeat
            | AgentxHeartbeat
            | AgentxRegistered
            | FleetNodeHealthReported
            | NodeHealthReported
            | DeploymentNodePhaseChanged
            | DeploymentInstanceHeartbeat
            | RuntimeAgentOnline => AtLeastOnce,

            // share 系统内部协调事实 → 至少一次（过去式事实·器官消费幂等·stigmergy）
            DemandAccepted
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
            | ShareConnectorHeartbeat => AtLeastOnce,

            // 公钥轮换事实 → 至少一次（订阅方幂等刷新公钥组·也可主动重拉 JWKS）
            AuthnKeyRotated => AtLeastOnce,
        }
    }

    /// Returns the Kafka topic name for this event type.
    ///
    /// Topic is derived from the first segment of the event code:
    /// `"entitlement.activated"` → `"entitlement"`.
    /// Calling code should append an environment prefix if needed via [`EventType::canonical_topic`].
    pub fn topic(self) -> &'static str {
        // Each event code's first dot-separated segment becomes the topic.
        let code = self.code();
        // Find the first dot — the slice before it is the topic prefix.
        match code.find('.') {
            Some(idx) => &code[..idx],
            None => code,
        }
    }

    /// Returns the canonical Kafka topic name for this event type.
    ///
    /// This is the authoritative topic string that producers and consumers MUST use.
    /// Consumers must not hardcode topic strings; use this method instead so that
    /// renaming an event type propagates automatically.
    ///
    /// Currently identical to [`EventType::topic`]; a future environment prefix can
    /// be injected here without changing call sites.
    pub fn canonical_topic(self) -> &'static str {
        self.topic()
    }

    /// Returns the full slice of all event types.
    pub fn all() -> &'static [Self] {
        &[
            // 原有 15 种
            EventType::EntitlementActivated,
            EventType::DeploymentAuthorized,
            EventType::CustomerInstanceActivated,
            EventType::CustomerInstanceHeartbeat,
            EventType::AgentxRegistered,
            EventType::AgentxHeartbeat,
            EventType::CommandDispatched,
            EventType::ExecutionReceipted,
            EventType::AuditEvidenceCreated,
            EventType::PaymentReceived,
            EventType::EntitlementRevoked,
            EventType::FleetNodeHealthReported,
            EventType::DeploymentPlanCreated,
            EventType::DeploymentNodePhaseChanged,
            EventType::DeploymentRollbackCompleted,
            // 新增 20 种（EOS 生产者侧裸串收口）
            EventType::DeploymentInstanceHeartbeat,
            EventType::DeploymentReceiptCreated,
            EventType::DeploymentNodeCompleted,
            EventType::DeploymentNodeFailed,
            EventType::EnterpriseFleetCreated,
            EventType::FleetCreated,
            EventType::NodeRegistered,
            EventType::RuntimeAgentRegistered,
            EventType::RuntimeAgentOnline,
            EventType::EnterpriseAgentCredentialProvisioned,
            EventType::EnterpriseAgentCredentialRotated,
            EventType::EnterpriseAgentCredentialRevoked,
            EventType::EnterpriseCrossProductReceiptRecorded,
            EventType::DatasourceRegistered,
            EventType::RepositoryRegistered,
            EventType::SpaceCreated,
            EventType::TodoGenerated,
            // Fleet 成员管理（EOS 裸串收口）
            EventType::EnterpriseFleetAgentAdded,
            EventType::NodeHealthReported,
            EventType::FleetCommandIssued,
            // ECC 商业事件
            EventType::EcommInboxCreated,
            EventType::EcommOrderCreated,
            EventType::EcommOrderPaid,
            // 组织成员 binding
            EventType::OrgMemberAdded,
            EventType::OrgMemberRemoved,
            // 订阅续期
            EventType::SubscriptionRenewed,
            // IM 会话消息（1 种）
            EventType::ConversationMessageCreated,
            // MAIL 跨产品事实事件（8 种）
            EventType::MailOutboundRequested,
            EventType::MailOutboundAccepted,
            EventType::MailOutboundDeferred,
            EventType::MailOutboundBounced,
            EventType::MailInboundReceived,
            EventType::MailInvoiceGenerated,
            EventType::MailBackupCompleted,
            EventType::MailReputationCheckCompleted,
            // share 系统内部协调事实（14 种）
            EventType::DemandAccepted,
            EventType::ShareMatchProposed,
            EventType::ShareMatchUnmet,
            EventType::BookingConfirmed,
            EventType::ShareMatchFeedback,
            EventType::ShareSupplyDeclared,
            EventType::ShareSupplyAdmitted,
            EventType::ShareSupplyChurned,
            EventType::ShareSupplyHealthChanged,
            EventType::ShareTrustScoreUpdated,
            EventType::ShareTrustSupplyThrottled,
            EventType::ShareTrustSupplyEvicted,
            EventType::ShareTrustSupplyReinstated,
            EventType::ShareConnectorHeartbeat,
            // 统一密钥派生 2.0.2 · 公钥轮换（1 种）
            EventType::AuthnKeyRotated,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_roundtrip_all() {
        for &et in EventType::all() {
            let code = et.code();
            let parsed =
                EventType::from_code(code).unwrap_or_else(|| panic!("from_code failed for {code}"));
            assert_eq!(et, parsed, "roundtrip failed for {code}");
        }
    }

    #[test]
    fn from_code_unknown_returns_none() {
        assert!(EventType::from_code("unknown.event").is_none());
    }

    #[test]
    fn all_has_65_variants() {
        assert_eq!(EventType::all().len(), 65);
    }

    #[test]
    fn retry_semantics_all_covered() {
        use crate::envelope::RetrySemantics;
        // Every variant must map to one of the three semantics — no panics allowed.
        for &et in EventType::all() {
            let sem = et.retry_semantics();
            // Spot-check expected classifications.
            match et {
                EventType::PaymentReceived
                | EventType::EntitlementActivated
                | EventType::EntitlementRevoked
                | EventType::DeploymentAuthorized
                | EventType::CustomerInstanceActivated
                | EventType::AuditEvidenceCreated
                | EventType::ExecutionReceipted
                | EventType::DeploymentPlanCreated
                | EventType::DeploymentRollbackCompleted
                | EventType::DeploymentReceiptCreated
                | EventType::DeploymentNodeCompleted
                | EventType::DeploymentNodeFailed
                | EventType::EnterpriseAgentCredentialProvisioned
                | EventType::EnterpriseAgentCredentialRotated
                | EventType::EnterpriseAgentCredentialRevoked
                | EventType::EnterpriseCrossProductReceiptRecorded
                | EventType::EnterpriseFleetCreated
                | EventType::FleetCreated
                | EventType::NodeRegistered
                | EventType::RuntimeAgentRegistered
                | EventType::DatasourceRegistered
                | EventType::RepositoryRegistered
                | EventType::SpaceCreated
                | EventType::TodoGenerated
                | EventType::EnterpriseFleetAgentAdded => {
                    assert_eq!(sem, RetrySemantics::ExactlyOnceViaOutbox, "{et:?}");
                }
                EventType::EcommInboxCreated
                | EventType::EcommOrderCreated
                | EventType::EcommOrderPaid => {
                    assert_eq!(sem, RetrySemantics::ExactlyOnceViaOutbox, "{et:?}");
                }
                EventType::OrgMemberAdded | EventType::OrgMemberRemoved => {
                    assert_eq!(sem, RetrySemantics::ExactlyOnceViaOutbox, "{et:?}");
                }
                EventType::SubscriptionRenewed => {
                    assert_eq!(sem, RetrySemantics::ExactlyOnceViaOutbox, "{et:?}");
                }
                EventType::CommandDispatched | EventType::FleetCommandIssued => {
                    assert_eq!(sem, RetrySemantics::AtMostOnce, "{et:?}");
                }
                EventType::CustomerInstanceHeartbeat
                | EventType::AgentxHeartbeat
                | EventType::AgentxRegistered
                | EventType::FleetNodeHealthReported
                | EventType::NodeHealthReported
                | EventType::DeploymentNodePhaseChanged
                | EventType::DeploymentInstanceHeartbeat
                | EventType::RuntimeAgentOnline
                | EventType::MailReputationCheckCompleted
                | EventType::ConversationMessageCreated => {
                    assert_eq!(sem, RetrySemantics::AtLeastOnce, "{et:?}");
                }
                EventType::MailOutboundRequested
                | EventType::MailOutboundAccepted
                | EventType::MailOutboundDeferred
                | EventType::MailOutboundBounced
                | EventType::MailInboundReceived
                | EventType::MailInvoiceGenerated
                | EventType::MailBackupCompleted => {
                    assert_eq!(sem, RetrySemantics::ExactlyOnceViaOutbox, "{et:?}");
                }
                EventType::DemandAccepted
                | EventType::ShareMatchProposed
                | EventType::ShareMatchUnmet
                | EventType::BookingConfirmed
                | EventType::ShareMatchFeedback
                | EventType::ShareSupplyDeclared
                | EventType::ShareSupplyAdmitted
                | EventType::ShareSupplyChurned
                | EventType::ShareSupplyHealthChanged
                | EventType::ShareTrustScoreUpdated
                | EventType::ShareTrustSupplyThrottled
                | EventType::ShareTrustSupplyEvicted
                | EventType::ShareTrustSupplyReinstated
                | EventType::ShareConnectorHeartbeat
                | EventType::AuthnKeyRotated => {
                    assert_eq!(sem, RetrySemantics::AtLeastOnce, "{et:?}");
                }
            }
        }
    }

    #[test]
    fn topic_returns_first_segment_of_code() {
        assert_eq!(EventType::EntitlementActivated.topic(), "entitlement");
        assert_eq!(EventType::EcommOrderCreated.topic(), "ecomm");
        assert_eq!(EventType::PaymentReceived.topic(), "payment");
        assert_eq!(EventType::OrgMemberAdded.topic(), "org");
        assert_eq!(EventType::CommandDispatched.topic(), "command");
    }

    #[test]
    fn canonical_topic_equals_topic() {
        for &et in EventType::all() {
            assert_eq!(
                et.canonical_topic(),
                et.topic(),
                "{et:?} canonical_topic != topic"
            );
        }
    }

    #[test]
    fn topic_non_empty_for_all_variants() {
        for &et in EventType::all() {
            assert!(!et.topic().is_empty(), "{et:?} topic must not be empty");
        }
    }

    #[test]
    fn exactly_once_includes_payment_and_entitlement() {
        use crate::envelope::RetrySemantics;
        assert_eq!(
            EventType::PaymentReceived.retry_semantics(),
            RetrySemantics::ExactlyOnceViaOutbox
        );
        assert_eq!(
            EventType::EntitlementActivated.retry_semantics(),
            RetrySemantics::ExactlyOnceViaOutbox
        );
    }
}
