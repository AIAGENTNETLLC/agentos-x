//! 审计事件（audit_event）+ 合规记录（compliance_record·状态机）+ 治理策略（governance_policy）
//! + 治理域统一错误 + schema 常量。
//!
//! 合规状态机：open → reviewing → passed / failed；passed / failed 为终态（reviewing→open 退回重审合法）。
//! 组织号取自 [`InstanceContext`]（实例级常量），不做跨租户 WHERE 过滤。
//!
//! 按新模型重裁（EOS 退役）：device / deployment-fleet / license 激活不在本域。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use office_suite_core::InstanceContext;

/// 治理专用 PG schema 名（与 hr/recruiting/customerservice/asset/office/… 隔离）。
pub const GOVERNANCE_SCHEMA: &str = "governance";

/// 治理领域统一错误。
#[derive(Debug, Error)]
pub enum GovernanceError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("validation: {0}")]
    Validation(String),
    #[error("invalid {field}: {value}")]
    InvalidEnum { field: &'static str, value: String },
    #[error("illegal status transition: {from} -> {to}")]
    IllegalTransition { from: String, to: String },
}

/// 合规记录状态机：open → reviewing → passed / failed。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComplianceStatus {
    /// 待审（新建合规事项）。
    Open,
    /// 审查中。
    Reviewing,
    /// 通过（终态）。
    Passed,
    /// 不通过（终态）。
    Failed,
}

impl ComplianceStatus {
    /// 落库字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Reviewing => "reviewing",
            Self::Passed => "passed",
            Self::Failed => "failed",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Result<Self, GovernanceError> {
        match s {
            "open" => Ok(Self::Open),
            "reviewing" => Ok(Self::Reviewing),
            "passed" => Ok(Self::Passed),
            "failed" => Ok(Self::Failed),
            other => Err(GovernanceError::InvalidEnum {
                field: "compliance_status",
                value: other.to_string(),
            }),
        }
    }

    /// 是否终态（passed / failed）。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Passed | Self::Failed)
    }

    /// 合法流转：open→reviewing·reviewing→passed·reviewing→failed·reviewing→open(退回重审)。
    pub fn can_transition_to(&self, to: ComplianceStatus) -> bool {
        use ComplianceStatus::*;
        matches!(
            (self, to),
            (Open, Reviewing)
                | (Reviewing, Passed)
                | (Reviewing, Failed)
                | (Reviewing, Open) // 退回重审
        )
    }
}

/// 审计事件（只追加·不改）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    pub audit_id: String,
    pub organization_id: String,
    /// 触发者 principal（人和 agent 平等·person:uuid / agent:uuid）。
    pub actor_principal_id: String,
    /// 动作（如 `approval.submit` / `member.add`）。
    pub action: String,
    /// 资源类型（可空·如 `ticket` / `member`）。
    pub resource_type: Option<String>,
    /// 资源 id（可空）。
    pub resource_id: Option<String>,
    /// 任意结构化明细。
    pub detail: serde_json::Value,
    pub created_at: DateTime<Utc>,
}

/// 合规检查记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComplianceRecord {
    pub record_id: String,
    pub organization_id: String,
    /// 合规类别（自由文本·如 `data_retention` / `access_review`）。
    pub category: String,
    pub status: ComplianceStatus,
    pub detail: serde_json::Value,
    /// 审查人 principal（可空·终审时填）。
    pub reviewed_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 治理策略（key→value JSONB·last-write-wins upsert）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GovernancePolicy {
    pub policy_id: String,
    pub organization_id: String,
    pub key: String,
    pub value: serde_json::Value,
    pub updated_by: Option<String>,
    pub updated_at: DateTime<Utc>,
}

/// 治理 store（审计 + 合规 + 策略·同 schema）。
#[derive(Clone)]
pub struct GovernanceStore {
    pool: PgPool,
    organization_id: String,
}

impl GovernanceStore {
    /// 用内置 PG 池 + 实例上下文构造。
    pub fn new(pool: PgPool, ctx: &InstanceContext) -> Self {
        Self {
            pool,
            organization_id: ctx.organization_id().to_string(),
        }
    }

    /// 测试 / 无 ctx 场景。
    pub fn with_organization(pool: PgPool, organization_id: impl Into<String>) -> Self {
        Self {
            pool,
            organization_id: organization_id.into(),
        }
    }

    /// 幂等建 audit_event / compliance_record / governance_policy 表。
    pub async fn ensure_schema(&self) -> Result<(), GovernanceError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {GOVERNANCE_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {GOVERNANCE_SCHEMA}.audit_event (
                audit_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                actor_principal_id TEXT NOT NULL,
                action TEXT NOT NULL,
                resource_type TEXT,
                resource_id TEXT,
                detail JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                created_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_governance_audit_actor
                ON {GOVERNANCE_SCHEMA}.audit_event (organization_id, actor_principal_id, created_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_governance_audit_action
                ON {GOVERNANCE_SCHEMA}.audit_event (organization_id, action, created_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {GOVERNANCE_SCHEMA}.compliance_record (
                record_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                category TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'open',
                detail JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                reviewed_by TEXT,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_governance_compliance_status
                ON {GOVERNANCE_SCHEMA}.compliance_record (organization_id, status, created_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {GOVERNANCE_SCHEMA}.governance_policy (
                policy_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                key TEXT NOT NULL,
                value JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                updated_by TEXT,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (organization_id, key)
            )"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // ── 审计事件 ──────────────────────────────────────────────────────────────

    /// 记一条审计事件（audit.record·只追加）。
    pub async fn record_audit(
        &self,
        actor_principal_id: &str,
        action: &str,
        resource_type: Option<&str>,
        resource_id: Option<&str>,
        detail: &serde_json::Value,
    ) -> Result<AuditEvent, GovernanceError> {
        if actor_principal_id.trim().is_empty() {
            return Err(GovernanceError::Validation(
                "actor_principal_id must not be empty".into(),
            ));
        }
        if action.trim().is_empty() {
            return Err(GovernanceError::Validation("action must not be empty".into()));
        }
        let now = Utc::now();
        let audit_id = format!("aud-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {GOVERNANCE_SCHEMA}.audit_event
                (audit_id, organization_id, actor_principal_id, action, resource_type, resource_id,
                 detail, created_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)"
        ))
        .bind(&audit_id)
        .bind(&self.organization_id)
        .bind(actor_principal_id)
        .bind(action)
        .bind(resource_type)
        .bind(resource_id)
        .bind(detail)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(AuditEvent {
            audit_id,
            organization_id: self.organization_id.clone(),
            actor_principal_id: actor_principal_id.to_string(),
            action: action.to_string(),
            resource_type: resource_type.map(ToOwned::to_owned),
            resource_id: resource_id.map(ToOwned::to_owned),
            detail: detail.clone(),
            created_at: now,
        })
    }

    /// 查审计事件（audit.query·按 actor/action 可选过滤·时间倒序）。
    pub async fn query_audit(
        &self,
        actor_principal_id: Option<&str>,
        action: Option<&str>,
        limit: i64,
    ) -> Result<Vec<AuditEvent>, GovernanceError> {
        let rows: Vec<AuditRow> = sqlx::query_as(&format!(
            "SELECT audit_id, organization_id, actor_principal_id, action, resource_type, resource_id,
                    detail, created_at
             FROM {GOVERNANCE_SCHEMA}.audit_event
             WHERE organization_id = $1
               AND ($2::text IS NULL OR actor_principal_id = $2)
               AND ($3::text IS NULL OR action = $3)
             ORDER BY created_at DESC LIMIT $4"
        ))
        .bind(&self.organization_id)
        .bind(actor_principal_id)
        .bind(action)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(AuditRow::into_domain).collect()
    }

    // ── 合规记录 ──────────────────────────────────────────────────────────────

    /// 建合规记录（compliance.record·起 open）。
    pub async fn create_compliance(
        &self,
        category: &str,
        detail: &serde_json::Value,
    ) -> Result<ComplianceRecord, GovernanceError> {
        if category.trim().is_empty() {
            return Err(GovernanceError::Validation(
                "category must not be empty".into(),
            ));
        }
        let now = Utc::now();
        let record_id = format!("cmp-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {GOVERNANCE_SCHEMA}.compliance_record
                (record_id, organization_id, category, status, detail, reviewed_by, created_at, updated_at)
             VALUES ($1,$2,$3,'open',$4,NULL,$5,$5)"
        ))
        .bind(&record_id)
        .bind(&self.organization_id)
        .bind(category)
        .bind(detail)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_compliance(&record_id).await
    }

    /// 读合规记录。
    pub async fn get_compliance(
        &self,
        record_id: &str,
    ) -> Result<ComplianceRecord, GovernanceError> {
        let row: Option<ComplianceRow> = sqlx::query_as(&format!(
            "SELECT record_id, organization_id, category, status, detail, reviewed_by,
                    created_at, updated_at
             FROM {GOVERNANCE_SCHEMA}.compliance_record
             WHERE record_id = $1 AND organization_id = $2"
        ))
        .bind(record_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| GovernanceError::NotFound(record_id.to_string()))?
            .into_domain()
    }

    /// 列合规记录（按状态可选过滤·组织内·创建倒序）。
    pub async fn list_compliance(
        &self,
        status: Option<ComplianceStatus>,
        limit: i64,
    ) -> Result<Vec<ComplianceRecord>, GovernanceError> {
        let rows: Vec<ComplianceRow> = match status {
            Some(st) => {
                sqlx::query_as(&format!(
                    "SELECT record_id, organization_id, category, status, detail, reviewed_by,
                            created_at, updated_at
                     FROM {GOVERNANCE_SCHEMA}.compliance_record
                     WHERE organization_id = $1 AND status = $2
                     ORDER BY created_at DESC LIMIT $3"
                ))
                .bind(&self.organization_id)
                .bind(st.as_str())
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(&format!(
                    "SELECT record_id, organization_id, category, status, detail, reviewed_by,
                            created_at, updated_at
                     FROM {GOVERNANCE_SCHEMA}.compliance_record
                     WHERE organization_id = $1
                     ORDER BY created_at DESC LIMIT $2"
                ))
                .bind(&self.organization_id)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.into_iter().map(ComplianceRow::into_domain).collect()
    }

    /// 合规状态流转（compliance.review·校合法跳变·终审填 reviewed_by）。
    pub async fn transition_compliance(
        &self,
        record_id: &str,
        to: ComplianceStatus,
        reviewed_by: Option<&str>,
    ) -> Result<ComplianceRecord, GovernanceError> {
        let record = self.get_compliance(record_id).await?;
        if !record.status.can_transition_to(to) {
            return Err(GovernanceError::IllegalTransition {
                from: record.status.as_str().to_string(),
                to: to.as_str().to_string(),
            });
        }
        let now = Utc::now();
        // 终审（passed/failed）落 reviewed_by；退回 open 清空。
        let reviewed = if to.is_terminal() {
            reviewed_by.map(ToOwned::to_owned).or(record.reviewed_by)
        } else if to == ComplianceStatus::Open {
            None
        } else {
            reviewed_by.map(ToOwned::to_owned).or(record.reviewed_by)
        };
        sqlx::query(&format!(
            "UPDATE {GOVERNANCE_SCHEMA}.compliance_record
             SET status = $1, reviewed_by = $2, updated_at = $3
             WHERE record_id = $4 AND organization_id = $5"
        ))
        .bind(to.as_str())
        .bind(&reviewed)
        .bind(now)
        .bind(record_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_compliance(record_id).await
    }

    // ── 治理策略 ──────────────────────────────────────────────────────────────

    /// 设治理策略（policy.set·approval_required·按 (org,key) upsert last-write-wins）。
    pub async fn set_policy(
        &self,
        key: &str,
        value: &serde_json::Value,
        updated_by: Option<&str>,
    ) -> Result<GovernancePolicy, GovernanceError> {
        if key.trim().is_empty() {
            return Err(GovernanceError::Validation("key must not be empty".into()));
        }
        let now = Utc::now();
        let policy_id = format!("pol-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {GOVERNANCE_SCHEMA}.governance_policy
                (policy_id, organization_id, key, value, updated_by, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6)
             ON CONFLICT (organization_id, key)
             DO UPDATE SET value = EXCLUDED.value, updated_by = EXCLUDED.updated_by,
                           updated_at = EXCLUDED.updated_at"
        ))
        .bind(&policy_id)
        .bind(&self.organization_id)
        .bind(key)
        .bind(value)
        .bind(updated_by)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_policy(key)
            .await?
            .ok_or_else(|| GovernanceError::NotFound(key.to_string()))
    }

    /// 读一条治理策略（按 key）。
    pub async fn get_policy(
        &self,
        key: &str,
    ) -> Result<Option<GovernancePolicy>, GovernanceError> {
        let row: Option<PolicyRow> = sqlx::query_as(&format!(
            "SELECT policy_id, organization_id, key, value, updated_by, updated_at
             FROM {GOVERNANCE_SCHEMA}.governance_policy
             WHERE organization_id = $1 AND key = $2"
        ))
        .bind(&self.organization_id)
        .bind(key)
        .fetch_optional(&self.pool)
        .await?;
        row.map(PolicyRow::into_domain).transpose()
    }

    /// 列治理策略（policy.query·组织内·按 key 排序·空 key 列全部）。
    pub async fn list_policies(
        &self,
        key: Option<&str>,
        limit: i64,
    ) -> Result<Vec<GovernancePolicy>, GovernanceError> {
        match key.filter(|k| !k.trim().is_empty()) {
            Some(k) => Ok(self.get_policy(k).await?.into_iter().collect()),
            None => {
                let rows: Vec<PolicyRow> = sqlx::query_as(&format!(
                    "SELECT policy_id, organization_id, key, value, updated_by, updated_at
                     FROM {GOVERNANCE_SCHEMA}.governance_policy
                     WHERE organization_id = $1
                     ORDER BY key ASC LIMIT $2"
                ))
                .bind(&self.organization_id)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?;
                rows.into_iter().map(PolicyRow::into_domain).collect()
            }
        }
    }
}

#[derive(sqlx::FromRow)]
struct AuditRow {
    audit_id: String,
    organization_id: String,
    actor_principal_id: String,
    action: String,
    resource_type: Option<String>,
    resource_id: Option<String>,
    detail: serde_json::Value,
    created_at: DateTime<Utc>,
}

impl AuditRow {
    fn into_domain(self) -> Result<AuditEvent, GovernanceError> {
        Ok(AuditEvent {
            audit_id: self.audit_id,
            organization_id: self.organization_id,
            actor_principal_id: self.actor_principal_id,
            action: self.action,
            resource_type: self.resource_type,
            resource_id: self.resource_id,
            detail: self.detail,
            created_at: self.created_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ComplianceRow {
    record_id: String,
    organization_id: String,
    category: String,
    status: String,
    detail: serde_json::Value,
    reviewed_by: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl ComplianceRow {
    fn into_domain(self) -> Result<ComplianceRecord, GovernanceError> {
        Ok(ComplianceRecord {
            record_id: self.record_id,
            organization_id: self.organization_id,
            category: self.category,
            status: ComplianceStatus::parse(&self.status)?,
            detail: self.detail,
            reviewed_by: self.reviewed_by,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct PolicyRow {
    policy_id: String,
    organization_id: String,
    key: String,
    value: serde_json::Value,
    updated_by: Option<String>,
    updated_at: DateTime<Utc>,
}

impl PolicyRow {
    fn into_domain(self) -> Result<GovernancePolicy, GovernanceError> {
        Ok(GovernancePolicy {
            policy_id: self.policy_id,
            organization_id: self.organization_id,
            key: self.key,
            value: self.value,
            updated_by: self.updated_by,
            updated_at: self.updated_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compliance_status_roundtrip() {
        for s in [
            ComplianceStatus::Open,
            ComplianceStatus::Reviewing,
            ComplianceStatus::Passed,
            ComplianceStatus::Failed,
        ] {
            assert_eq!(ComplianceStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(ComplianceStatus::parse("x").is_err());
    }

    #[test]
    fn compliance_status_machine() {
        use ComplianceStatus::*;
        assert!(Open.can_transition_to(Reviewing));
        assert!(Reviewing.can_transition_to(Passed));
        assert!(Reviewing.can_transition_to(Failed));
        // 退回重审。
        assert!(Reviewing.can_transition_to(Open));
        // 非法。
        assert!(!Open.can_transition_to(Passed));
        assert!(!Open.can_transition_to(Failed));
        assert!(!Passed.can_transition_to(Open));
        assert!(!Failed.can_transition_to(Reviewing));
        assert!(!Passed.can_transition_to(Failed));
        // 终态。
        assert!(Passed.is_terminal());
        assert!(Failed.is_terminal());
        assert!(!Open.is_terminal());
        assert!(!Reviewing.is_terminal());
    }
}
