//! 员工档案 + 入离职/异动（lifecycle·重塑自 EOS migration 0022 + 0084）。
//!
//! EOS `enterprise_employee_profiles`（员工档案·绑 department_id）+
//! `enterprise_employee_lifecycle_changes`（入职/转岗/调部门/离职异动·审批状态机
//! pending→approved/rejected）。单租户重塑：删 organization_id WHERE，组织号常量；
//! principal_type 折叠进 principal_id 命名空间。

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::department::{HrError, HR_SCHEMA};

/// 员工状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmployeeStatus {
    /// 在职。
    Active,
    /// 停职 / 休假。
    Suspended,
    /// 已离职。
    Terminated,
}

impl EmployeeStatus {
    /// 落库字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Suspended => "suspended",
            Self::Terminated => "terminated",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Result<Self, HrError> {
        match s {
            "active" => Ok(Self::Active),
            "suspended" => Ok(Self::Suspended),
            "terminated" => Ok(Self::Terminated),
            other => Err(HrError::InvalidEnum {
                field: "employee_status",
                value: other.to_string(),
            }),
        }
    }
}

/// 异动类型（入职/转岗/调部门/调薪/离职）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleChangeType {
    /// 入职。
    Onboard,
    /// 转岗（换岗位）。
    Transfer,
    /// 调部门。
    DepartmentMove,
    /// 离职。
    Offboard,
}

impl LifecycleChangeType {
    /// 落库字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Onboard => "onboard",
            Self::Transfer => "transfer",
            Self::DepartmentMove => "department_move",
            Self::Offboard => "offboard",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Result<Self, HrError> {
        match s {
            "onboard" => Ok(Self::Onboard),
            "transfer" => Ok(Self::Transfer),
            "department_move" => Ok(Self::DepartmentMove),
            "offboard" => Ok(Self::Offboard),
            other => Err(HrError::InvalidEnum {
                field: "lifecycle_change_type",
                value: other.to_string(),
            }),
        }
    }
}

/// 异动审批状态机。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleChangeStatus {
    /// 待审批。
    Pending,
    /// 已通过（生效）。
    Approved,
    /// 已驳回。
    Rejected,
    /// 申请人撤回。
    Withdrawn,
}

impl LifecycleChangeStatus {
    /// 落库字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Withdrawn => "withdrawn",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Result<Self, HrError> {
        match s {
            "pending" => Ok(Self::Pending),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            "withdrawn" => Ok(Self::Withdrawn),
            other => Err(HrError::InvalidEnum {
                field: "lifecycle_change_status",
                value: other.to_string(),
            }),
        }
    }

    /// 是否终态。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Approved | Self::Rejected | Self::Withdrawn)
    }

    /// 合法流转：仅 pending → {approved, rejected, withdrawn}。
    pub fn can_transition_to(&self, to: LifecycleChangeStatus) -> bool {
        use LifecycleChangeStatus::*;
        matches!(
            (self, to),
            (Pending, Approved) | (Pending, Rejected) | (Pending, Withdrawn)
        )
    }
}

/// 员工档案。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmployeeProfile {
    pub employee_id: String,
    pub organization_id: String,
    /// 员工 principal（`person:` / `agent:` 前缀·人和 agent 平等）。
    pub principal_id: String,
    pub employee_number: Option<String>,
    pub department_id: Option<String>,
    pub position: Option<String>,
    pub hire_date: Option<NaiveDate>,
    pub status: EmployeeStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 异动记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LifecycleChange {
    pub change_id: String,
    pub organization_id: String,
    pub employee_id: String,
    pub change_type: LifecycleChangeType,
    pub status: LifecycleChangeStatus,
    pub effective_date: NaiveDate,
    pub from_department_id: Option<String>,
    pub to_department_id: Option<String>,
    pub from_position: Option<String>,
    pub to_position: Option<String>,
    pub reviewer_principal_id: String,
    pub comment: Option<String>,
    pub decided_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 员工 + 异动 store。
#[derive(Clone)]
pub struct EmployeeStore {
    pool: PgPool,
    organization_id: String,
}

impl EmployeeStore {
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

    /// 幂等建员工档案 + 异动表。
    pub async fn ensure_schema(&self) -> Result<(), HrError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {HR_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {HR_SCHEMA}.employee_profiles (
                employee_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                principal_id TEXT NOT NULL,
                employee_number TEXT,
                department_id TEXT REFERENCES {HR_SCHEMA}.departments(department_id) ON DELETE SET NULL,
                position TEXT,
                hire_date DATE,
                status TEXT NOT NULL DEFAULT 'active',
                metadata JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (organization_id, principal_id)
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {HR_SCHEMA}.employee_lifecycle_changes (
                change_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                employee_id TEXT NOT NULL REFERENCES {HR_SCHEMA}.employee_profiles(employee_id) ON DELETE CASCADE,
                change_type TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'pending',
                effective_date DATE NOT NULL,
                from_department_id TEXT,
                to_department_id TEXT,
                from_position TEXT,
                to_position TEXT,
                reviewer_principal_id TEXT NOT NULL,
                comment TEXT,
                decided_at TIMESTAMPTZ,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 创建员工档案。
    pub async fn create_employee(
        &self,
        principal_id: &str,
        employee_number: Option<&str>,
        department_id: Option<&str>,
        position: Option<&str>,
        hire_date: Option<NaiveDate>,
    ) -> Result<EmployeeProfile, HrError> {
        if principal_id.trim().is_empty() {
            return Err(HrError::Validation("principal_id must not be empty".into()));
        }
        let now = Utc::now();
        let employee_id = format!("emp-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {HR_SCHEMA}.employee_profiles
                (employee_id, organization_id, principal_id, employee_number,
                 department_id, position, hire_date, status, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,'active',$8,$8)"
        ))
        .bind(&employee_id)
        .bind(&self.organization_id)
        .bind(principal_id)
        .bind(employee_number)
        .bind(department_id)
        .bind(position)
        .bind(hire_date)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(EmployeeProfile {
            employee_id,
            organization_id: self.organization_id.clone(),
            principal_id: principal_id.to_string(),
            employee_number: employee_number.map(ToOwned::to_owned),
            department_id: department_id.map(ToOwned::to_owned),
            position: position.map(ToOwned::to_owned),
            hire_date,
            status: EmployeeStatus::Active,
            created_at: now,
            updated_at: now,
        })
    }

    /// 读员工档案。
    pub async fn get_employee(&self, employee_id: &str) -> Result<EmployeeProfile, HrError> {
        let row: Option<EmployeeRow> = sqlx::query_as(&format!(
            "SELECT employee_id, organization_id, principal_id, employee_number,
                    department_id, position, hire_date, status, created_at, updated_at
             FROM {HR_SCHEMA}.employee_profiles
             WHERE employee_id = $1 AND organization_id = $2"
        ))
        .bind(employee_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| HrError::NotFound(employee_id.to_string()))?
            .into_domain()
    }

    /// 列出某部门员工（组织内）。
    pub async fn list_by_department(
        &self,
        department_id: &str,
    ) -> Result<Vec<EmployeeProfile>, HrError> {
        let rows: Vec<EmployeeRow> = sqlx::query_as(&format!(
            "SELECT employee_id, organization_id, principal_id, employee_number,
                    department_id, position, hire_date, status, created_at, updated_at
             FROM {HR_SCHEMA}.employee_profiles
             WHERE organization_id = $1 AND department_id = $2
             ORDER BY created_at ASC"
        ))
        .bind(&self.organization_id)
        .bind(department_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(EmployeeRow::into_domain).collect()
    }

    /// 列出组织内全部员工（数据导出用 · 不分部门）。
    pub async fn list_all_employees(&self, limit: i64) -> Result<Vec<EmployeeProfile>, HrError> {
        let rows: Vec<EmployeeRow> = sqlx::query_as(&format!(
            "SELECT employee_id, organization_id, principal_id, employee_number,
                    department_id, position, hire_date, status, created_at, updated_at
             FROM {HR_SCHEMA}.employee_profiles
             WHERE organization_id = $1
             ORDER BY created_at ASC LIMIT $2"
        ))
        .bind(&self.organization_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(EmployeeRow::into_domain).collect()
    }

    /// 发起异动（状态固定起 pending）。
    #[allow(clippy::too_many_arguments)]
    pub async fn open_lifecycle_change(
        &self,
        employee_id: &str,
        change_type: LifecycleChangeType,
        effective_date: NaiveDate,
        to_department_id: Option<&str>,
        to_position: Option<&str>,
        reviewer_principal_id: &str,
    ) -> Result<LifecycleChange, HrError> {
        let emp = self.get_employee(employee_id).await?;
        if reviewer_principal_id.trim().is_empty() {
            return Err(HrError::Validation("reviewer_principal_id must not be empty".into()));
        }
        let now = Utc::now();
        let change_id = format!("lcc-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {HR_SCHEMA}.employee_lifecycle_changes
                (change_id, organization_id, employee_id, change_type, status, effective_date,
                 from_department_id, to_department_id, from_position, to_position,
                 reviewer_principal_id, created_at, updated_at)
             VALUES ($1,$2,$3,$4,'pending',$5,$6,$7,$8,$9,$10,$11,$11)"
        ))
        .bind(&change_id)
        .bind(&self.organization_id)
        .bind(employee_id)
        .bind(change_type.as_str())
        .bind(effective_date)
        .bind(&emp.department_id)
        .bind(to_department_id)
        .bind(&emp.position)
        .bind(to_position)
        .bind(reviewer_principal_id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(LifecycleChange {
            change_id,
            organization_id: self.organization_id.clone(),
            employee_id: employee_id.to_string(),
            change_type,
            status: LifecycleChangeStatus::Pending,
            effective_date,
            from_department_id: emp.department_id,
            to_department_id: to_department_id.map(ToOwned::to_owned),
            from_position: emp.position,
            to_position: to_position.map(ToOwned::to_owned),
            reviewer_principal_id: reviewer_principal_id.to_string(),
            comment: None,
            decided_at: None,
            created_at: now,
            updated_at: now,
        })
    }

    /// 读异动。
    pub async fn get_lifecycle_change(&self, change_id: &str) -> Result<LifecycleChange, HrError> {
        let row: Option<LifecycleChangeRow> = sqlx::query_as(&format!(
            "SELECT change_id, organization_id, employee_id, change_type, status, effective_date,
                    from_department_id, to_department_id, from_position, to_position,
                    reviewer_principal_id, comment, decided_at, created_at, updated_at
             FROM {HR_SCHEMA}.employee_lifecycle_changes
             WHERE change_id = $1 AND organization_id = $2"
        ))
        .bind(change_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| HrError::NotFound(change_id.to_string()))?
            .into_domain()
    }

    /// 裁决异动（pending→approved/rejected/withdrawn·校状态机·拦非法跳变）。
    ///
    /// approved 且为转岗/调部门时，把目标部门/岗位回写员工档案（异动生效）。
    pub async fn decide_lifecycle_change(
        &self,
        change_id: &str,
        to: LifecycleChangeStatus,
        comment: Option<&str>,
    ) -> Result<LifecycleChange, HrError> {
        let change = self.get_lifecycle_change(change_id).await?;
        if !change.status.can_transition_to(to) {
            return Err(HrError::IllegalTransition {
                from: change.status.as_str().to_string(),
                to: to.as_str().to_string(),
            });
        }
        let now = Utc::now();
        let mut tx = self.pool.begin().await?;
        sqlx::query(&format!(
            "UPDATE {HR_SCHEMA}.employee_lifecycle_changes
             SET status = $1, comment = COALESCE($2, comment), decided_at = $3, updated_at = $3
             WHERE change_id = $4 AND organization_id = $5"
        ))
        .bind(to.as_str())
        .bind(comment)
        .bind(now)
        .bind(change_id)
        .bind(&self.organization_id)
        .execute(&mut *tx)
        .await?;

        // approved → 异动生效，回写员工档案。
        if to == LifecycleChangeStatus::Approved {
            let new_status = match change.change_type {
                LifecycleChangeType::Offboard => Some(EmployeeStatus::Terminated),
                _ => None,
            };
            sqlx::query(&format!(
                "UPDATE {HR_SCHEMA}.employee_profiles
                 SET department_id = COALESCE($1, department_id),
                     position = COALESCE($2, position),
                     status = COALESCE($3, status),
                     updated_at = $4
                 WHERE employee_id = $5 AND organization_id = $6"
            ))
            .bind(&change.to_department_id)
            .bind(&change.to_position)
            .bind(new_status.map(|s| s.as_str()))
            .bind(now)
            .bind(&change.employee_id)
            .bind(&self.organization_id)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        self.get_lifecycle_change(change_id).await
    }
}

#[derive(sqlx::FromRow)]
struct EmployeeRow {
    employee_id: String,
    organization_id: String,
    principal_id: String,
    employee_number: Option<String>,
    department_id: Option<String>,
    position: Option<String>,
    hire_date: Option<NaiveDate>,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl EmployeeRow {
    fn into_domain(self) -> Result<EmployeeProfile, HrError> {
        Ok(EmployeeProfile {
            employee_id: self.employee_id,
            organization_id: self.organization_id,
            principal_id: self.principal_id,
            employee_number: self.employee_number,
            department_id: self.department_id,
            position: self.position,
            hire_date: self.hire_date,
            status: EmployeeStatus::parse(&self.status)?,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct LifecycleChangeRow {
    change_id: String,
    organization_id: String,
    employee_id: String,
    change_type: String,
    status: String,
    effective_date: NaiveDate,
    from_department_id: Option<String>,
    to_department_id: Option<String>,
    from_position: Option<String>,
    to_position: Option<String>,
    reviewer_principal_id: String,
    comment: Option<String>,
    decided_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl LifecycleChangeRow {
    fn into_domain(self) -> Result<LifecycleChange, HrError> {
        Ok(LifecycleChange {
            change_id: self.change_id,
            organization_id: self.organization_id,
            employee_id: self.employee_id,
            change_type: LifecycleChangeType::parse(&self.change_type)?,
            status: LifecycleChangeStatus::parse(&self.status)?,
            effective_date: self.effective_date,
            from_department_id: self.from_department_id,
            to_department_id: self.to_department_id,
            from_position: self.from_position,
            to_position: self.to_position,
            reviewer_principal_id: self.reviewer_principal_id,
            comment: self.comment,
            decided_at: self.decided_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn employee_status_roundtrip() {
        for s in [
            EmployeeStatus::Active,
            EmployeeStatus::Suspended,
            EmployeeStatus::Terminated,
        ] {
            assert_eq!(EmployeeStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(EmployeeStatus::parse("x").is_err());
    }

    #[test]
    fn lifecycle_change_type_roundtrip() {
        for t in [
            LifecycleChangeType::Onboard,
            LifecycleChangeType::Transfer,
            LifecycleChangeType::DepartmentMove,
            LifecycleChangeType::Offboard,
        ] {
            assert_eq!(LifecycleChangeType::parse(t.as_str()).unwrap(), t);
        }
        assert!(LifecycleChangeType::parse("x").is_err());
    }

    #[test]
    fn lifecycle_status_machine() {
        use LifecycleChangeStatus::*;
        assert!(Pending.can_transition_to(Approved));
        assert!(Pending.can_transition_to(Rejected));
        assert!(Pending.can_transition_to(Withdrawn));
        // 终态不可再转。
        assert!(!Approved.can_transition_to(Rejected));
        assert!(!Rejected.can_transition_to(Approved));
        assert!(!Withdrawn.can_transition_to(Approved));
        // pending 不能自转。
        assert!(!Pending.can_transition_to(Pending));
        assert!(Approved.is_terminal() && Rejected.is_terminal() && Withdrawn.is_terminal());
        assert!(!Pending.is_terminal());
    }
}
