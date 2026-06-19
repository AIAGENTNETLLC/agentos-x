use crate::{EventPayload, EventType};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DeploymentAuthorizedPayload {
    pub customer_instance_id: String,
    pub license_id: String,
    pub organization_id: String,
    /// 🔴 弃用(2.0.2)：install_token 反验层已杀(kent 2025-05-25·身份免费·验证只在树根)。
    /// 无生产者再写此字段(EOS deployment authorize 零引用)。`#[serde(default)]` 向后兼容:
    /// 旧事件含此串仍可反序列化·新事件可省(默认空串)。下次 catalog 大版本移除。
    #[serde(default)]
    pub install_token_jti: String,
    pub authorized_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for DeploymentAuthorizedPayload {
    fn event_type() -> EventType {
        EventType::DeploymentAuthorized
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DeploymentPlanCreatedPayload {
    pub plan_id: String,
    pub organization_id: String,
    pub fleet_id: String,
    pub target_node_count: u32,
    pub created_by: String,
}

impl EventPayload for DeploymentPlanCreatedPayload {
    fn event_type() -> EventType {
        EventType::DeploymentPlanCreated
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DeploymentNodePhaseChangedPayload {
    pub plan_id: String,
    pub node_id: String,
    pub from_phase: String,
    pub to_phase: String,
    pub changed_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for DeploymentNodePhaseChangedPayload {
    fn event_type() -> EventType {
        EventType::DeploymentNodePhaseChanged
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DeploymentRollbackCompletedPayload {
    pub plan_id: String,
    pub rollback_target: String,
    pub completed_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for DeploymentRollbackCompletedPayload {
    fn event_type() -> EventType {
        EventType::DeploymentRollbackCompleted
    }
}

// ── DeploymentInstanceHeartbeat ───────────────────────────────────────────────

/// 部署实例心跳事件（在线状态持续刷新）。
///
/// 字段来自 `EventType::DeploymentInstanceHeartbeat.code()` 对应的 outbox 写入：
/// `{ "deployment_instance": summary, "actor": actor }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DeploymentInstanceHeartbeatPayload {
    /// 部署记录 ID（deployment_instances.deployment_id）。
    pub deployment_id: String,
    /// 实例 ID（deployment_instances.instance_id）。
    pub instance_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 当前部署状态（active / pending / failed 等）。
    pub status: String,
    /// 当前健康状态（healthy / degraded / unhealthy）。
    pub health: String,
    /// 当前运行版本。
    pub version: Option<String>,
    /// 心跳时间。
    pub heartbeat_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for DeploymentInstanceHeartbeatPayload {
    fn event_type() -> EventType {
        EventType::DeploymentInstanceHeartbeat
    }
}

// ── DeploymentReceiptCreated ──────────────────────────────────────────────────

/// 部署收据创建事件（节点执行结果写回）。
///
/// 字段来自多处 `EventType::DeploymentReceiptCreated.code()` outbox 写入的公共子集：
/// `{ "receipt_id", "plan_id", "node_id", "fleet_id", "phase", "status", ... }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DeploymentReceiptCreatedPayload {
    /// 收据记录 ID。
    pub receipt_id: String,
    /// 关联部署计划 ID。
    pub plan_id: String,
    /// 执行节点 ID（无 node_id 时留空）。
    #[serde(default)]
    pub node_id: Option<String>,
    /// Fleet ID。
    pub fleet_id: String,
    /// 部署阶段（preflight / install / health_check 等）。
    pub phase: String,
    /// 执行结果（completed / blocked / failed / timeout）。
    pub status: String,
    /// 错误码（可选）。
    #[serde(default)]
    pub error_code: Option<String>,
}

impl EventPayload for DeploymentReceiptCreatedPayload {
    fn event_type() -> EventType {
        EventType::DeploymentReceiptCreated
    }
}

// ── DeploymentNodeCompleted ───────────────────────────────────────────────────

/// 部署节点执行完成事件。
///
/// 字段来自 `EventType::DeploymentNodeCompleted.code()` outbox 写入：
/// `{ "plan_id", "node_id", "fleet_id", "phase", "status" }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DeploymentNodeCompletedPayload {
    /// 部署计划 ID。
    pub plan_id: String,
    /// 完成节点 ID。
    pub node_id: String,
    /// Fleet ID。
    pub fleet_id: String,
    /// 完成阶段。
    pub phase: String,
    /// 最终状态（completed）。
    pub status: String,
}

impl EventPayload for DeploymentNodeCompletedPayload {
    fn event_type() -> EventType {
        EventType::DeploymentNodeCompleted
    }
}

// ── DeploymentNodeFailed ──────────────────────────────────────────────────────

/// 部署节点执行失败事件。
///
/// 字段来自 `EventType::DeploymentNodeFailed.code()` 多处 outbox 写入的公共子集：
/// `{ "plan_id", "fleet_id", "organization_id", "phase"?, "status", "error_code"? }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DeploymentNodeFailedPayload {
    /// 部署计划 ID。
    pub plan_id: String,
    /// Fleet ID。
    pub fleet_id: String,
    /// 所属组织。
    #[serde(default)]
    pub organization_id: Option<String>,
    /// 失败节点 ID（部分写入路径不含，留 optional）。
    #[serde(default)]
    pub node_id: Option<String>,
    /// 失败阶段（preflight / install / timeout 等）。
    #[serde(default)]
    pub phase: Option<String>,
    /// 失败状态描述（blocked / failed / timeout）。
    pub status: String,
    /// 错误码（可选）。
    #[serde(default)]
    pub error_code: Option<String>,
}

impl EventPayload for DeploymentNodeFailedPayload {
    fn event_type() -> EventType {
        EventType::DeploymentNodeFailed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deployment_authorized_roundtrip() {
        let p = DeploymentAuthorizedPayload {
            customer_instance_id: "ci-1".into(),
            license_id: "lic-1".into(),
            organization_id: "org-1".into(),
            install_token_jti: "jti-abc".into(),
            authorized_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: DeploymentAuthorizedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.install_token_jti, p2.install_token_jti);
        assert_eq!(
            DeploymentAuthorizedPayload::event_type(),
            EventType::DeploymentAuthorized
        );
    }

    #[test]
    fn deployment_plan_created_roundtrip() {
        let p = DeploymentPlanCreatedPayload {
            plan_id: "plan-1".into(),
            organization_id: "org-1".into(),
            fleet_id: "fleet-1".into(),
            target_node_count: 3,
            created_by: "user-1".into(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: DeploymentPlanCreatedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.target_node_count, p2.target_node_count);
        assert_eq!(
            DeploymentPlanCreatedPayload::event_type(),
            EventType::DeploymentPlanCreated
        );
    }

    #[test]
    fn deployment_node_phase_changed_roundtrip() {
        let p = DeploymentNodePhaseChangedPayload {
            plan_id: "plan-1".into(),
            node_id: "node-1".into(),
            from_phase: "pending".into(),
            to_phase: "running".into(),
            changed_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: DeploymentNodePhaseChangedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.to_phase, p2.to_phase);
        assert_eq!(
            DeploymentNodePhaseChangedPayload::event_type(),
            EventType::DeploymentNodePhaseChanged
        );
    }

    #[test]
    fn deployment_rollback_completed_roundtrip() {
        let p = DeploymentRollbackCompletedPayload {
            plan_id: "plan-1".into(),
            rollback_target: "v1.2.0".into(),
            completed_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: DeploymentRollbackCompletedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.rollback_target, p2.rollback_target);
        assert_eq!(
            DeploymentRollbackCompletedPayload::event_type(),
            EventType::DeploymentRollbackCompleted
        );
    }

    #[test]
    fn deployment_instance_heartbeat_roundtrip() {
        let p = DeploymentInstanceHeartbeatPayload {
            deployment_id: "deploy-1".into(),
            instance_id: "inst-1".into(),
            organization_id: "org-1".into(),
            status: "active".into(),
            health: "healthy".into(),
            version: Some("1.2.0".into()),
            heartbeat_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: DeploymentInstanceHeartbeatPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.health, p2.health);
        assert_eq!(
            DeploymentInstanceHeartbeatPayload::event_type(),
            EventType::DeploymentInstanceHeartbeat
        );
    }

    #[test]
    fn deployment_receipt_created_roundtrip() {
        let p = DeploymentReceiptCreatedPayload {
            receipt_id: "rcpt-1".into(),
            plan_id: "plan-1".into(),
            node_id: Some("node-1".into()),
            fleet_id: "fleet-1".into(),
            phase: "install".into(),
            status: "completed".into(),
            error_code: None,
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: DeploymentReceiptCreatedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.status, p2.status);
        assert_eq!(
            DeploymentReceiptCreatedPayload::event_type(),
            EventType::DeploymentReceiptCreated
        );
    }

    #[test]
    fn deployment_node_completed_roundtrip() {
        let p = DeploymentNodeCompletedPayload {
            plan_id: "plan-1".into(),
            node_id: "node-1".into(),
            fleet_id: "fleet-1".into(),
            phase: "install".into(),
            status: "completed".into(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: DeploymentNodeCompletedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.phase, p2.phase);
        assert_eq!(
            DeploymentNodeCompletedPayload::event_type(),
            EventType::DeploymentNodeCompleted
        );
    }

    #[test]
    fn deployment_node_failed_roundtrip() {
        let p = DeploymentNodeFailedPayload {
            plan_id: "plan-1".into(),
            fleet_id: "fleet-1".into(),
            organization_id: Some("org-1".into()),
            node_id: Some("node-1".into()),
            phase: Some("preflight".into()),
            status: "blocked".into(),
            error_code: Some("credential_revoked".into()),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: DeploymentNodeFailedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.error_code, p2.error_code);
        assert_eq!(
            DeploymentNodeFailedPayload::event_type(),
            EventType::DeploymentNodeFailed
        );
    }
}
