//! 岗位 + 汇报线（重塑自 EOS migration 0054）。
//!
//! EOS `enterprise_job_positions`（岗位·job_family/job_level/rank_order）+
//! `enterprise_reporting_lines`（员工↔上级汇报关系·direct/dotted）。
//! 单租户重塑：删 organization_id WHERE，组织号取 InstanceContext 常量；
//! principal_type 折叠进 principal_id 命名空间（`person:` / `agent:` 前缀·对齐
//! AgentNet 人和 agent 平等的 principal_id 命名空间），不再单列 principal_type。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::department::{HrError, HR_SCHEMA};

/// 岗位。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobPosition {
    pub position_id: String,
    pub organization_id: String,
    pub title: String,
    pub job_family: Option<String>,
    pub job_level: Option<String>,
    /// 职级排序（数值·越大越高·用于排序展示）。
    pub rank_order: i32,
    pub description: Option<String>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 汇报关系类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportingRelationship {
    /// 实线（直接上级）。
    Direct,
    /// 虚线（矩阵 / 项目）。
    Dotted,
}

impl ReportingRelationship {
    /// 落库字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Dotted => "dotted",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Result<Self, HrError> {
        match s {
            "direct" => Ok(Self::Direct),
            "dotted" => Ok(Self::Dotted),
            other => Err(HrError::InvalidEnum {
                field: "reporting_relationship",
                value: other.to_string(),
            }),
        }
    }
}

/// 汇报线（员工 → 上级·principal_id 含 `person:`/`agent:` 前缀）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportingLine {
    pub line_id: String,
    pub organization_id: String,
    pub employee_principal_id: String,
    pub manager_principal_id: String,
    pub relationship: ReportingRelationship,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 岗位 + 汇报线 store。
#[derive(Clone)]
pub struct PositionStore {
    pool: PgPool,
    organization_id: String,
}

impl PositionStore {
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

    /// 幂等建岗位 + 汇报线表。
    pub async fn ensure_schema(&self) -> Result<(), HrError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {HR_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {HR_SCHEMA}.job_positions (
                position_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                title TEXT NOT NULL,
                job_family TEXT,
                job_level TEXT,
                rank_order INTEGER NOT NULL DEFAULT 0,
                description TEXT,
                status TEXT NOT NULL DEFAULT 'active',
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (organization_id, title, job_level)
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {HR_SCHEMA}.reporting_lines (
                line_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                employee_principal_id TEXT NOT NULL,
                manager_principal_id TEXT NOT NULL,
                relationship TEXT NOT NULL DEFAULT 'direct',
                status TEXT NOT NULL DEFAULT 'active',
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (organization_id, employee_principal_id, relationship)
            )"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 创建岗位。
    pub async fn create_position(
        &self,
        title: &str,
        job_family: Option<&str>,
        job_level: Option<&str>,
        rank_order: i32,
        description: Option<&str>,
    ) -> Result<JobPosition, HrError> {
        if title.trim().is_empty() {
            return Err(HrError::Validation("position title must not be empty".into()));
        }
        let now = Utc::now();
        let position_id = format!("pos-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {HR_SCHEMA}.job_positions
                (position_id, organization_id, title, job_family, job_level, rank_order,
                 description, status, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,'active',$8,$8)"
        ))
        .bind(&position_id)
        .bind(&self.organization_id)
        .bind(title)
        .bind(job_family)
        .bind(job_level)
        .bind(rank_order)
        .bind(description)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(JobPosition {
            position_id,
            organization_id: self.organization_id.clone(),
            title: title.to_string(),
            job_family: job_family.map(ToOwned::to_owned),
            job_level: job_level.map(ToOwned::to_owned),
            rank_order,
            description: description.map(ToOwned::to_owned),
            status: "active".into(),
            created_at: now,
            updated_at: now,
        })
    }

    /// 列出岗位（按职级排序·组织内）。
    pub async fn list_positions(&self) -> Result<Vec<JobPosition>, HrError> {
        let rows: Vec<PositionRow> = sqlx::query_as(&format!(
            "SELECT position_id, organization_id, title, job_family, job_level, rank_order,
                    description, status, created_at, updated_at
             FROM {HR_SCHEMA}.job_positions
             WHERE organization_id = $1
             ORDER BY rank_order DESC, title ASC"
        ))
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(PositionRow::into_domain).collect())
    }

    /// 设置/更新员工的某类汇报关系（幂等·按 (employee, relationship) upsert）。
    pub async fn set_reporting_line(
        &self,
        employee_principal_id: &str,
        manager_principal_id: &str,
        relationship: ReportingRelationship,
    ) -> Result<ReportingLine, HrError> {
        if employee_principal_id == manager_principal_id {
            return Err(HrError::Validation(
                "employee cannot report to themselves".into(),
            ));
        }
        let now = Utc::now();
        let line_id = format!("rl-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {HR_SCHEMA}.reporting_lines
                (line_id, organization_id, employee_principal_id, manager_principal_id,
                 relationship, status, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,'active',$6,$6)
             ON CONFLICT (organization_id, employee_principal_id, relationship)
             DO UPDATE SET manager_principal_id = EXCLUDED.manager_principal_id,
                           status = 'active', updated_at = EXCLUDED.updated_at"
        ))
        .bind(&line_id)
        .bind(&self.organization_id)
        .bind(employee_principal_id)
        .bind(manager_principal_id)
        .bind(relationship.as_str())
        .bind(now)
        .execute(&self.pool)
        .await?;
        // upsert 后回读（拿稳定 line_id）。
        let row: ReportingLineRow = sqlx::query_as(&format!(
            "SELECT line_id, organization_id, employee_principal_id, manager_principal_id,
                    relationship, status, created_at, updated_at
             FROM {HR_SCHEMA}.reporting_lines
             WHERE organization_id = $1 AND employee_principal_id = $2 AND relationship = $3"
        ))
        .bind(&self.organization_id)
        .bind(employee_principal_id)
        .bind(relationship.as_str())
        .fetch_one(&self.pool)
        .await?;
        row.into_domain()
    }

    /// 列出某上级的直接下属（按汇报线）。
    pub async fn direct_reports(
        &self,
        manager_principal_id: &str,
    ) -> Result<Vec<ReportingLine>, HrError> {
        let rows: Vec<ReportingLineRow> = sqlx::query_as(&format!(
            "SELECT line_id, organization_id, employee_principal_id, manager_principal_id,
                    relationship, status, created_at, updated_at
             FROM {HR_SCHEMA}.reporting_lines
             WHERE organization_id = $1 AND manager_principal_id = $2 AND status = 'active'
             ORDER BY created_at ASC"
        ))
        .bind(&self.organization_id)
        .bind(manager_principal_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(ReportingLineRow::into_domain).collect()
    }
}

#[derive(sqlx::FromRow)]
struct PositionRow {
    position_id: String,
    organization_id: String,
    title: String,
    job_family: Option<String>,
    job_level: Option<String>,
    rank_order: i32,
    description: Option<String>,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl PositionRow {
    fn into_domain(self) -> JobPosition {
        JobPosition {
            position_id: self.position_id,
            organization_id: self.organization_id,
            title: self.title,
            job_family: self.job_family,
            job_level: self.job_level,
            rank_order: self.rank_order,
            description: self.description,
            status: self.status,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

#[derive(sqlx::FromRow)]
struct ReportingLineRow {
    line_id: String,
    organization_id: String,
    employee_principal_id: String,
    manager_principal_id: String,
    relationship: String,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl ReportingLineRow {
    fn into_domain(self) -> Result<ReportingLine, HrError> {
        Ok(ReportingLine {
            line_id: self.line_id,
            organization_id: self.organization_id,
            employee_principal_id: self.employee_principal_id,
            manager_principal_id: self.manager_principal_id,
            relationship: ReportingRelationship::parse(&self.relationship)?,
            status: self.status,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reporting_relationship_roundtrip() {
        for r in [ReportingRelationship::Direct, ReportingRelationship::Dotted] {
            assert_eq!(ReportingRelationship::parse(r.as_str()).unwrap(), r);
        }
        assert!(ReportingRelationship::parse("nope").is_err());
    }
}
