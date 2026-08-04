//! 考勤 + 请假（重塑自 EOS migration 0022 + 0057）。
//!
//! EOS `enterprise_attendance_records`（每员工每日一条·clock_in/out·normal/late/absent）+
//! `enterprise_leave_requests`（请假申请→审批·pending→approved/rejected/withdrawn）。
//! 单租户重塑：删 organization_id WHERE，组织号常量；请假状态机对齐 EOS 语义。
//! 请假审批可关联 office-approval（reviewer 决议·本 crate 只存状态机，复杂多步审批挂 office-approval）。

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::department::{HrError, HR_SCHEMA};

/// 考勤状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttendanceStatus {
    /// 正常。
    Normal,
    /// 迟到。
    Late,
    /// 早退。
    EarlyLeave,
    /// 缺勤。
    Absent,
    /// 请假（关联请假单）。
    OnLeave,
}

impl AttendanceStatus {
    /// 落库字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Late => "late",
            Self::EarlyLeave => "early_leave",
            Self::Absent => "absent",
            Self::OnLeave => "on_leave",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Result<Self, HrError> {
        match s {
            "normal" => Ok(Self::Normal),
            "late" => Ok(Self::Late),
            "early_leave" => Ok(Self::EarlyLeave),
            "absent" => Ok(Self::Absent),
            "on_leave" => Ok(Self::OnLeave),
            other => Err(HrError::InvalidEnum {
                field: "attendance_status",
                value: other.to_string(),
            }),
        }
    }
}

/// 请假审批状态机。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaveStatus {
    /// 待审批。
    Pending,
    /// 已批准。
    Approved,
    /// 已驳回。
    Rejected,
    /// 申请人撤回。
    Withdrawn,
}

impl LeaveStatus {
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
                field: "leave_status",
                value: other.to_string(),
            }),
        }
    }

    /// 是否终态。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Approved | Self::Rejected | Self::Withdrawn)
    }

    /// 合法流转：仅 pending → {approved, rejected, withdrawn}。
    pub fn can_transition_to(&self, to: LeaveStatus) -> bool {
        use LeaveStatus::*;
        matches!(
            (self, to),
            (Pending, Approved) | (Pending, Rejected) | (Pending, Withdrawn)
        )
    }
}

/// 考勤记录（每员工每日一条）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttendanceRecord {
    pub record_id: String,
    pub organization_id: String,
    pub employee_id: String,
    pub date: NaiveDate,
    pub clock_in: Option<DateTime<Utc>>,
    pub clock_out: Option<DateTime<Utc>>,
    pub status: AttendanceStatus,
    pub remark: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 请假单。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeaveRequest {
    pub leave_id: String,
    pub organization_id: String,
    /// 申请人 principal（`person:`/`agent:` 前缀）。
    pub applicant_principal_id: String,
    /// 假别（年假/事假/病假…·自由文本·避免硬编码国别假别）。
    pub leave_type: String,
    pub start_date: NaiveDate,
    pub end_date: NaiveDate,
    pub reason: Option<String>,
    pub status: LeaveStatus,
    pub approver_principal_id: Option<String>,
    pub decision_comment: Option<String>,
    pub decided_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 考勤 + 请假 store。
#[derive(Clone)]
pub struct AttendanceStore {
    pool: PgPool,
    organization_id: String,
}

impl AttendanceStore {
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

    /// 幂等建考勤 + 请假表。
    pub async fn ensure_schema(&self) -> Result<(), HrError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {HR_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {HR_SCHEMA}.attendance_records (
                record_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                employee_id TEXT NOT NULL REFERENCES {HR_SCHEMA}.employee_profiles(employee_id) ON DELETE CASCADE,
                date DATE NOT NULL,
                clock_in TIMESTAMPTZ,
                clock_out TIMESTAMPTZ,
                status TEXT NOT NULL DEFAULT 'normal',
                remark TEXT,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (employee_id, date)
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {HR_SCHEMA}.leave_requests (
                leave_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                applicant_principal_id TEXT NOT NULL,
                leave_type TEXT NOT NULL,
                start_date DATE NOT NULL,
                end_date DATE NOT NULL,
                reason TEXT,
                status TEXT NOT NULL DEFAULT 'pending',
                approver_principal_id TEXT,
                decision_comment TEXT,
                decided_at TIMESTAMPTZ,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_hr_leave_requests_status
                ON {HR_SCHEMA}.leave_requests (organization_id, status, created_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 打卡（每员工每日一条·幂等 upsert·clock_in 不覆盖已有 clock_out）。
    pub async fn punch(
        &self,
        employee_id: &str,
        date: NaiveDate,
        clock_in: Option<DateTime<Utc>>,
        clock_out: Option<DateTime<Utc>>,
        status: AttendanceStatus,
    ) -> Result<AttendanceRecord, HrError> {
        let now = Utc::now();
        let record_id = format!("att-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {HR_SCHEMA}.attendance_records
                (record_id, organization_id, employee_id, date, clock_in, clock_out,
                 status, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$8)
             ON CONFLICT (employee_id, date) DO UPDATE SET
                 clock_in = COALESCE(EXCLUDED.clock_in, {HR_SCHEMA}.attendance_records.clock_in),
                 clock_out = COALESCE(EXCLUDED.clock_out, {HR_SCHEMA}.attendance_records.clock_out),
                 status = EXCLUDED.status,
                 updated_at = EXCLUDED.updated_at"
        ))
        .bind(&record_id)
        .bind(&self.organization_id)
        .bind(employee_id)
        .bind(date)
        .bind(clock_in)
        .bind(clock_out)
        .bind(status.as_str())
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_attendance(employee_id, date).await
    }

    /// 读某员工某日考勤。
    pub async fn get_attendance(
        &self,
        employee_id: &str,
        date: NaiveDate,
    ) -> Result<AttendanceRecord, HrError> {
        let row: Option<AttendanceRow> = sqlx::query_as(&format!(
            "SELECT record_id, organization_id, employee_id, date, clock_in, clock_out,
                    status, remark, created_at, updated_at
             FROM {HR_SCHEMA}.attendance_records
             WHERE employee_id = $1 AND date = $2 AND organization_id = $3"
        ))
        .bind(employee_id)
        .bind(date)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| HrError::NotFound(format!("{employee_id}@{date}")))?
            .into_domain()
    }

    /// 列出某员工日期区间考勤（含端点·按日期升序）。
    pub async fn list_attendance(
        &self,
        employee_id: &str,
        from: NaiveDate,
        to: NaiveDate,
    ) -> Result<Vec<AttendanceRecord>, HrError> {
        let rows: Vec<AttendanceRow> = sqlx::query_as(&format!(
            "SELECT record_id, organization_id, employee_id, date, clock_in, clock_out,
                    status, remark, created_at, updated_at
             FROM {HR_SCHEMA}.attendance_records
             WHERE employee_id = $1 AND organization_id = $2 AND date BETWEEN $3 AND $4
             ORDER BY date ASC"
        ))
        .bind(employee_id)
        .bind(&self.organization_id)
        .bind(from)
        .bind(to)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(AttendanceRow::into_domain).collect()
    }

    /// 列出组织内全部考勤记录（数据导出用 · 不限员工/日期）。
    pub async fn list_all_attendance(&self, limit: i64) -> Result<Vec<AttendanceRecord>, HrError> {
        let rows: Vec<AttendanceRow> = sqlx::query_as(&format!(
            "SELECT record_id, organization_id, employee_id, date, clock_in, clock_out,
                    status, remark, created_at, updated_at
             FROM {HR_SCHEMA}.attendance_records
             WHERE organization_id = $1
             ORDER BY date DESC LIMIT $2"
        ))
        .bind(&self.organization_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(AttendanceRow::into_domain).collect()
    }

    /// 提交请假申请（状态固定起 pending·校日期区间合法）。
    pub async fn submit_leave(
        &self,
        applicant_principal_id: &str,
        leave_type: &str,
        start_date: NaiveDate,
        end_date: NaiveDate,
        reason: Option<&str>,
    ) -> Result<LeaveRequest, HrError> {
        if applicant_principal_id.trim().is_empty() {
            return Err(HrError::Validation("applicant must not be empty".into()));
        }
        if leave_type.trim().is_empty() {
            return Err(HrError::Validation("leave_type must not be empty".into()));
        }
        if end_date < start_date {
            return Err(HrError::Validation("end_date must not precede start_date".into()));
        }
        let now = Utc::now();
        let leave_id = format!("lv-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {HR_SCHEMA}.leave_requests
                (leave_id, organization_id, applicant_principal_id, leave_type,
                 start_date, end_date, reason, status, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,'pending',$8,$8)"
        ))
        .bind(&leave_id)
        .bind(&self.organization_id)
        .bind(applicant_principal_id)
        .bind(leave_type)
        .bind(start_date)
        .bind(end_date)
        .bind(reason)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(LeaveRequest {
            leave_id,
            organization_id: self.organization_id.clone(),
            applicant_principal_id: applicant_principal_id.to_string(),
            leave_type: leave_type.to_string(),
            start_date,
            end_date,
            reason: reason.map(ToOwned::to_owned),
            status: LeaveStatus::Pending,
            approver_principal_id: None,
            decision_comment: None,
            decided_at: None,
            created_at: now,
            updated_at: now,
        })
    }

    /// 读请假单。
    pub async fn get_leave(&self, leave_id: &str) -> Result<LeaveRequest, HrError> {
        let row: Option<LeaveRow> = sqlx::query_as(&format!(
            "SELECT leave_id, organization_id, applicant_principal_id, leave_type,
                    start_date, end_date, reason, status, approver_principal_id,
                    decision_comment, decided_at, created_at, updated_at
             FROM {HR_SCHEMA}.leave_requests
             WHERE leave_id = $1 AND organization_id = $2"
        ))
        .bind(leave_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| HrError::NotFound(leave_id.to_string()))?
            .into_domain()
    }

    /// 列出某状态请假单（组织内·按创建倒序）。
    pub async fn list_leaves(
        &self,
        status: Option<LeaveStatus>,
        limit: i64,
    ) -> Result<Vec<LeaveRequest>, HrError> {
        let rows: Vec<LeaveRow> = match status {
            Some(st) => {
                sqlx::query_as(&format!(
                    "SELECT leave_id, organization_id, applicant_principal_id, leave_type,
                            start_date, end_date, reason, status, approver_principal_id,
                            decision_comment, decided_at, created_at, updated_at
                     FROM {HR_SCHEMA}.leave_requests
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
                    "SELECT leave_id, organization_id, applicant_principal_id, leave_type,
                            start_date, end_date, reason, status, approver_principal_id,
                            decision_comment, decided_at, created_at, updated_at
                     FROM {HR_SCHEMA}.leave_requests
                     WHERE organization_id = $1
                     ORDER BY created_at DESC LIMIT $2"
                ))
                .bind(&self.organization_id)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.into_iter().map(LeaveRow::into_domain).collect()
    }

    /// 裁决请假（pending→approved/rejected/withdrawn·校状态机·拦非法跳变）。
    pub async fn decide_leave(
        &self,
        leave_id: &str,
        to: LeaveStatus,
        approver_principal_id: &str,
        comment: Option<&str>,
    ) -> Result<LeaveRequest, HrError> {
        let leave = self.get_leave(leave_id).await?;
        if !leave.status.can_transition_to(to) {
            return Err(HrError::IllegalTransition {
                from: leave.status.as_str().to_string(),
                to: to.as_str().to_string(),
            });
        }
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {HR_SCHEMA}.leave_requests
             SET status = $1, approver_principal_id = $2, decision_comment = COALESCE($3, decision_comment),
                 decided_at = $4, updated_at = $4
             WHERE leave_id = $5 AND organization_id = $6"
        ))
        .bind(to.as_str())
        .bind(approver_principal_id)
        .bind(comment)
        .bind(now)
        .bind(leave_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_leave(leave_id).await
    }
}

#[derive(sqlx::FromRow)]
struct AttendanceRow {
    record_id: String,
    organization_id: String,
    employee_id: String,
    date: NaiveDate,
    clock_in: Option<DateTime<Utc>>,
    clock_out: Option<DateTime<Utc>>,
    status: String,
    remark: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl AttendanceRow {
    fn into_domain(self) -> Result<AttendanceRecord, HrError> {
        Ok(AttendanceRecord {
            record_id: self.record_id,
            organization_id: self.organization_id,
            employee_id: self.employee_id,
            date: self.date,
            clock_in: self.clock_in,
            clock_out: self.clock_out,
            status: AttendanceStatus::parse(&self.status)?,
            remark: self.remark,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct LeaveRow {
    leave_id: String,
    organization_id: String,
    applicant_principal_id: String,
    leave_type: String,
    start_date: NaiveDate,
    end_date: NaiveDate,
    reason: Option<String>,
    status: String,
    approver_principal_id: Option<String>,
    decision_comment: Option<String>,
    decided_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl LeaveRow {
    fn into_domain(self) -> Result<LeaveRequest, HrError> {
        Ok(LeaveRequest {
            leave_id: self.leave_id,
            organization_id: self.organization_id,
            applicant_principal_id: self.applicant_principal_id,
            leave_type: self.leave_type,
            start_date: self.start_date,
            end_date: self.end_date,
            reason: self.reason,
            status: LeaveStatus::parse(&self.status)?,
            approver_principal_id: self.approver_principal_id,
            decision_comment: self.decision_comment,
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
    fn attendance_status_roundtrip() {
        for s in [
            AttendanceStatus::Normal,
            AttendanceStatus::Late,
            AttendanceStatus::EarlyLeave,
            AttendanceStatus::Absent,
            AttendanceStatus::OnLeave,
        ] {
            assert_eq!(AttendanceStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(AttendanceStatus::parse("x").is_err());
    }

    #[test]
    fn leave_status_machine() {
        use LeaveStatus::*;
        assert!(Pending.can_transition_to(Approved));
        assert!(Pending.can_transition_to(Rejected));
        assert!(Pending.can_transition_to(Withdrawn));
        assert!(!Approved.can_transition_to(Rejected));
        assert!(!Rejected.can_transition_to(Approved));
        assert!(!Withdrawn.can_transition_to(Pending));
        assert!(!Pending.can_transition_to(Pending));
        assert!(Approved.is_terminal() && Rejected.is_terminal() && Withdrawn.is_terminal());
        assert!(!Pending.is_terminal());
    }
}
