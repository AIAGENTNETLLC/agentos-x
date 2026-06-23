//! 组织成员（org_member）+ 组织域统一错误 + schema 常量。
//!
//! 成员状态机：active → suspended → removed；suspended → active（恢复合法）；removed 终态。
//! 成员类型：human / agent（人和 agent 平等·principal_id 命名空间 person: / agent:）。
//! 角色：自由文本（如 admin / member）。组织号取自 [`InstanceContext`]（实例级常量）。
//!
//! 🔴 只是成员目录·**不持 credentials**（agent-credentials / controlled-secrets 归树根 agent-identity）。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use office_suite_core::InstanceContext;

/// 组织成员专用 PG schema 名（与 hr/recruiting/governance/office/… 隔离）。
pub const ORG_DIRECTORY_SCHEMA: &str = "org_directory";

/// 组织域统一错误。
#[derive(Debug, Error)]
pub enum OrgError {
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
    #[error("already a member: {0}")]
    AlreadyMember(String),
}

/// 成员类型（人和 agent 平等）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberType {
    /// 人类成员。
    Human,
    /// agent 成员。
    Agent,
}

impl MemberType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Agent => "agent",
        }
    }

    pub fn parse(s: &str) -> Result<Self, OrgError> {
        match s {
            "human" => Ok(Self::Human),
            "agent" => Ok(Self::Agent),
            other => Err(OrgError::InvalidEnum {
                field: "member_type",
                value: other.to_string(),
            }),
        }
    }
}

/// 成员状态机：active → suspended → removed。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberStatus {
    /// 在册。
    Active,
    /// 停用（保留记录·可恢复）。
    Suspended,
    /// 已移除（终态）。
    Removed,
}

impl MemberStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Suspended => "suspended",
            Self::Removed => "removed",
        }
    }

    pub fn parse(s: &str) -> Result<Self, OrgError> {
        match s {
            "active" => Ok(Self::Active),
            "suspended" => Ok(Self::Suspended),
            "removed" => Ok(Self::Removed),
            other => Err(OrgError::InvalidEnum {
                field: "member_status",
                value: other.to_string(),
            }),
        }
    }

    /// 是否终态（removed）。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Removed)
    }

    /// 合法流转：active→suspended·suspended→active(恢复)·{active,suspended}→removed。
    pub fn can_transition_to(&self, to: MemberStatus) -> bool {
        use MemberStatus::*;
        matches!(
            (self, to),
            (Active, Suspended)
                | (Suspended, Active) // 恢复
                | (Active, Removed)
                | (Suspended, Removed)
        )
    }
}

/// 组织成员（成员目录·不持 credentials）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrgMember {
    pub member_id: String,
    pub organization_id: String,
    /// principal id（人和 agent 平等·person:uuid / agent:uuid）。
    pub principal_id: String,
    pub display_name: String,
    pub member_type: MemberType,
    /// 角色（自由文本·如 admin / member）。
    pub role: String,
    pub status: MemberStatus,
    pub joined_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 组织成员 store。
#[derive(Clone)]
pub struct OrgMemberStore {
    pool: PgPool,
    organization_id: String,
}

impl OrgMemberStore {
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

    /// 幂等建 org_member 表。
    pub async fn ensure_schema(&self) -> Result<(), OrgError> {
        sqlx::query(&format!(
            "CREATE SCHEMA IF NOT EXISTS {ORG_DIRECTORY_SCHEMA}"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {ORG_DIRECTORY_SCHEMA}.org_member (
                member_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                principal_id TEXT NOT NULL,
                display_name TEXT NOT NULL,
                member_type TEXT NOT NULL DEFAULT 'human',
                role TEXT NOT NULL DEFAULT 'member',
                status TEXT NOT NULL DEFAULT 'active',
                joined_at TIMESTAMPTZ NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (organization_id, principal_id)
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_org_member_status
                ON {ORG_DIRECTORY_SCHEMA}.org_member (organization_id, status, joined_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 加成员（member.add·起 active·(org,principal) 唯一·重复报 AlreadyMember）。
    pub async fn add_member(
        &self,
        principal_id: &str,
        display_name: &str,
        member_type: MemberType,
        role: &str,
    ) -> Result<OrgMember, OrgError> {
        if principal_id.trim().is_empty() {
            return Err(OrgError::Validation("principal_id must not be empty".into()));
        }
        if display_name.trim().is_empty() {
            return Err(OrgError::Validation("display_name must not be empty".into()));
        }
        let role = if role.trim().is_empty() { "member" } else { role };
        // 已存在（任意状态）则报错（恢复用 member.update set_status）。
        if let Some(existing) = self.find_by_principal(principal_id).await? {
            return Err(OrgError::AlreadyMember(existing.member_id));
        }
        let now = Utc::now();
        let member_id = format!("mem-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {ORG_DIRECTORY_SCHEMA}.org_member
                (member_id, organization_id, principal_id, display_name, member_type, role, status,
                 joined_at, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,'active',$7,$7,$7)"
        ))
        .bind(&member_id)
        .bind(&self.organization_id)
        .bind(principal_id)
        .bind(display_name)
        .bind(member_type.as_str())
        .bind(role)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_member(&member_id).await
    }

    /// 读成员（按 member_id）。
    pub async fn get_member(&self, member_id: &str) -> Result<OrgMember, OrgError> {
        let row: Option<MemberRow> = sqlx::query_as(&format!(
            "SELECT member_id, organization_id, principal_id, display_name, member_type, role,
                    status, joined_at, created_at, updated_at
             FROM {ORG_DIRECTORY_SCHEMA}.org_member
             WHERE member_id = $1 AND organization_id = $2"
        ))
        .bind(member_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| OrgError::NotFound(member_id.to_string()))?
            .into_domain()
    }

    /// 按 principal_id 找成员（可空·组织内唯一）。
    pub async fn find_by_principal(
        &self,
        principal_id: &str,
    ) -> Result<Option<OrgMember>, OrgError> {
        let row: Option<MemberRow> = sqlx::query_as(&format!(
            "SELECT member_id, organization_id, principal_id, display_name, member_type, role,
                    status, joined_at, created_at, updated_at
             FROM {ORG_DIRECTORY_SCHEMA}.org_member
             WHERE principal_id = $1 AND organization_id = $2"
        ))
        .bind(principal_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(MemberRow::into_domain).transpose()
    }

    /// 更新成员（member.update·改 display_name / role / 状态·任意子集）。
    ///
    /// status 走状态机校验（active↔suspended·→removed）。
    pub async fn update_member(
        &self,
        member_id: &str,
        display_name: Option<&str>,
        role: Option<&str>,
        status: Option<MemberStatus>,
    ) -> Result<OrgMember, OrgError> {
        let member = self.get_member(member_id).await?;
        if let Some(to) = status {
            if to != member.status && !member.status.can_transition_to(to) {
                return Err(OrgError::IllegalTransition {
                    from: member.status.as_str().to_string(),
                    to: to.as_str().to_string(),
                });
            }
        }
        let new_name = display_name.unwrap_or(&member.display_name);
        let new_role = role.unwrap_or(&member.role);
        let new_status = status.unwrap_or(member.status);
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {ORG_DIRECTORY_SCHEMA}.org_member
             SET display_name = $1, role = $2, status = $3, updated_at = $4
             WHERE member_id = $5 AND organization_id = $6"
        ))
        .bind(new_name)
        .bind(new_role)
        .bind(new_status.as_str())
        .bind(now)
        .bind(member_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_member(member_id).await
    }

    /// 移除成员（member.remove·→ removed 终态·走状态机）。
    pub async fn remove_member(&self, member_id: &str) -> Result<OrgMember, OrgError> {
        self.update_member(member_id, None, None, Some(MemberStatus::Removed))
            .await
    }

    /// 列成员（member.list·按状态可选过滤·组织内·加入时间倒序）。
    pub async fn list_members(
        &self,
        status: Option<MemberStatus>,
        limit: i64,
    ) -> Result<Vec<OrgMember>, OrgError> {
        let rows: Vec<MemberRow> = match status {
            Some(st) => {
                sqlx::query_as(&format!(
                    "SELECT member_id, organization_id, principal_id, display_name, member_type, role,
                            status, joined_at, created_at, updated_at
                     FROM {ORG_DIRECTORY_SCHEMA}.org_member
                     WHERE organization_id = $1 AND status = $2
                     ORDER BY joined_at DESC LIMIT $3"
                ))
                .bind(&self.organization_id)
                .bind(st.as_str())
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(&format!(
                    "SELECT member_id, organization_id, principal_id, display_name, member_type, role,
                            status, joined_at, created_at, updated_at
                     FROM {ORG_DIRECTORY_SCHEMA}.org_member
                     WHERE organization_id = $1
                     ORDER BY joined_at DESC LIMIT $2"
                ))
                .bind(&self.organization_id)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.into_iter().map(MemberRow::into_domain).collect()
    }

    /// 检索成员（member.query·按关键词 ILIKE display_name / principal_id / role·空关键词列全部）。
    pub async fn query_members(
        &self,
        keyword: Option<&str>,
        limit: i64,
    ) -> Result<Vec<OrgMember>, OrgError> {
        match keyword.filter(|k| !k.trim().is_empty()) {
            Some(k) => {
                let pat = format!("%{k}%");
                let rows: Vec<MemberRow> = sqlx::query_as(&format!(
                    "SELECT member_id, organization_id, principal_id, display_name, member_type, role,
                            status, joined_at, created_at, updated_at
                     FROM {ORG_DIRECTORY_SCHEMA}.org_member
                     WHERE organization_id = $1
                       AND (display_name ILIKE $2 OR principal_id ILIKE $2 OR role ILIKE $2)
                     ORDER BY joined_at DESC LIMIT $3"
                ))
                .bind(&self.organization_id)
                .bind(&pat)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?;
                rows.into_iter().map(MemberRow::into_domain).collect()
            }
            None => self.list_members(None, limit).await,
        }
    }
}

#[derive(sqlx::FromRow)]
struct MemberRow {
    member_id: String,
    organization_id: String,
    principal_id: String,
    display_name: String,
    member_type: String,
    role: String,
    status: String,
    joined_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl MemberRow {
    fn into_domain(self) -> Result<OrgMember, OrgError> {
        Ok(OrgMember {
            member_id: self.member_id,
            organization_id: self.organization_id,
            principal_id: self.principal_id,
            display_name: self.display_name,
            member_type: MemberType::parse(&self.member_type)?,
            role: self.role,
            status: MemberStatus::parse(&self.status)?,
            joined_at: self.joined_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_type_roundtrip() {
        for t in [MemberType::Human, MemberType::Agent] {
            assert_eq!(MemberType::parse(t.as_str()).unwrap(), t);
        }
        assert!(MemberType::parse("x").is_err());
    }

    #[test]
    fn member_status_roundtrip() {
        for s in [
            MemberStatus::Active,
            MemberStatus::Suspended,
            MemberStatus::Removed,
        ] {
            assert_eq!(MemberStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(MemberStatus::parse("x").is_err());
    }

    #[test]
    fn member_status_machine() {
        use MemberStatus::*;
        assert!(Active.can_transition_to(Suspended));
        // 恢复。
        assert!(Suspended.can_transition_to(Active));
        assert!(Active.can_transition_to(Removed));
        assert!(Suspended.can_transition_to(Removed));
        // 非法。
        assert!(!Removed.can_transition_to(Active));
        assert!(!Removed.can_transition_to(Suspended));
        assert!(!Active.can_transition_to(Active));
        // 终态。
        assert!(Removed.is_terminal());
        assert!(!Active.is_terminal());
        assert!(!Suspended.is_terminal());
    }
}
