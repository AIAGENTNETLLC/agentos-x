//! 邮箱申请（mailbox_request）+ 邮箱域统一错误 + schema 常量。
//!
//! 申请状态机：pending → approved → provisioned；pending → rejected；approved → rejected（批后撤销）。
//! provisioned / rejected 为终态。
//! 组织号取自 [`InstanceContext`]（实例级常量），不做跨租户 WHERE 过滤。
//!
//! 🔴 真 provision 调 MAIL 留 TODO：approve 置 status=approved·实际调 MAIL provision 端点
//!    = TODO(MAIL·待 codex-mail 确认 provision 端点)。本骨架只做申请 + 审批状态机·不假接 MAIL。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use office_suite_core::InstanceContext;

/// 邮箱申请专用 PG schema 名（与 hr/recruiting/governance/org/office/… 隔离）。
pub const MAILBOX_SCHEMA: &str = "mailbox";

/// 邮箱领域统一错误。
#[derive(Debug, Error)]
pub enum MailboxError {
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

/// 邮箱申请状态机：pending → approved → provisioned；pending/approved → rejected。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestStatus {
    /// 待审批（新建申请）。
    Pending,
    /// 已批准（待 provision·🔴 真 provision 调 MAIL 留 TODO）。
    Approved,
    /// 已开通（MAIL provision 完成·终态·mail_account_ref 回填）。
    Provisioned,
    /// 已驳回（终态）。
    Rejected,
}

impl RequestStatus {
    /// 落库字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Provisioned => "provisioned",
            Self::Rejected => "rejected",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Result<Self, MailboxError> {
        match s {
            "pending" => Ok(Self::Pending),
            "approved" => Ok(Self::Approved),
            "provisioned" => Ok(Self::Provisioned),
            "rejected" => Ok(Self::Rejected),
            other => Err(MailboxError::InvalidEnum {
                field: "request_status",
                value: other.to_string(),
            }),
        }
    }

    /// 是否终态（provisioned / rejected）。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Provisioned | Self::Rejected)
    }

    /// 合法流转：pending→approved·pending→rejected·approved→provisioned·approved→rejected(批后撤销)。
    pub fn can_transition_to(&self, to: RequestStatus) -> bool {
        use RequestStatus::*;
        matches!(
            (self, to),
            (Pending, Approved)
                | (Pending, Rejected)
                | (Approved, Provisioned)
                | (Approved, Rejected) // 批后撤销
        )
    }
}

/// 邮箱申请单。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MailboxRequest {
    pub request_id: String,
    pub organization_id: String,
    /// 申请人 principal（人和 agent 平等·person:uuid / agent:uuid）。
    pub requester_principal_id: String,
    /// 期望邮箱地址（如 alice@org.example）。
    pub desired_address: String,
    /// 用途说明（可空）。
    pub purpose: Option<String>,
    pub status: RequestStatus,
    /// 审批人 principal（可空·批/驳时填）。
    pub approved_by: Option<String>,
    /// provision 完成时间（可空·MAIL 返回后填）。
    pub provisioned_at: Option<DateTime<Utc>>,
    /// MAIL 返的账号引用（可空·provision 后回填·🔴 当前留 TODO 不假接）。
    pub mail_account_ref: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 邮箱申请 store。
#[derive(Clone)]
pub struct MailboxRequestStore {
    pool: PgPool,
    organization_id: String,
}

impl MailboxRequestStore {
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

    /// 幂等建 mailbox_request 表。
    pub async fn ensure_schema(&self) -> Result<(), MailboxError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {MAILBOX_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {MAILBOX_SCHEMA}.mailbox_request (
                request_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                requester_principal_id TEXT NOT NULL,
                desired_address TEXT NOT NULL,
                purpose TEXT,
                status TEXT NOT NULL DEFAULT 'pending',
                approved_by TEXT,
                provisioned_at TIMESTAMPTZ,
                mail_account_ref TEXT,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_mailbox_request_status
                ON {MAILBOX_SCHEMA}.mailbox_request (organization_id, status, created_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 建申请（request.create·起 pending）。
    pub async fn create_request(
        &self,
        requester_principal_id: &str,
        desired_address: &str,
        purpose: Option<&str>,
    ) -> Result<MailboxRequest, MailboxError> {
        if requester_principal_id.trim().is_empty() {
            return Err(MailboxError::Validation(
                "requester_principal_id must not be empty".into(),
            ));
        }
        if desired_address.trim().is_empty() {
            return Err(MailboxError::Validation(
                "desired_address must not be empty".into(),
            ));
        }
        let now = Utc::now();
        let request_id = format!("mbx-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {MAILBOX_SCHEMA}.mailbox_request
                (request_id, organization_id, requester_principal_id, desired_address, purpose,
                 status, approved_by, provisioned_at, mail_account_ref, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,'pending',NULL,NULL,NULL,$6,$6)"
        ))
        .bind(&request_id)
        .bind(&self.organization_id)
        .bind(requester_principal_id)
        .bind(desired_address)
        .bind(purpose)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_request(&request_id).await
    }

    /// 读申请。
    pub async fn get_request(&self, request_id: &str) -> Result<MailboxRequest, MailboxError> {
        let row: Option<RequestRow> = sqlx::query_as(&format!(
            "SELECT request_id, organization_id, requester_principal_id, desired_address, purpose,
                    status, approved_by, provisioned_at, mail_account_ref, created_at, updated_at
             FROM {MAILBOX_SCHEMA}.mailbox_request
             WHERE request_id = $1 AND organization_id = $2"
        ))
        .bind(request_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| MailboxError::NotFound(request_id.to_string()))?
            .into_domain()
    }

    /// 列申请（按状态可选过滤·组织内·创建倒序）。
    pub async fn list_requests(
        &self,
        status: Option<RequestStatus>,
        limit: i64,
    ) -> Result<Vec<MailboxRequest>, MailboxError> {
        let rows: Vec<RequestRow> = match status {
            Some(st) => {
                sqlx::query_as(&format!(
                    "SELECT request_id, organization_id, requester_principal_id, desired_address, purpose,
                            status, approved_by, provisioned_at, mail_account_ref, created_at, updated_at
                     FROM {MAILBOX_SCHEMA}.mailbox_request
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
                    "SELECT request_id, organization_id, requester_principal_id, desired_address, purpose,
                            status, approved_by, provisioned_at, mail_account_ref, created_at, updated_at
                     FROM {MAILBOX_SCHEMA}.mailbox_request
                     WHERE organization_id = $1
                     ORDER BY created_at DESC LIMIT $2"
                ))
                .bind(&self.organization_id)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.into_iter().map(RequestRow::into_domain).collect()
    }

    /// 批准申请（request.approve·approval_required·pending→approved·填 approved_by）。
    ///
    /// 🔴 TODO(MAIL·待 codex-mail 确认 provision 端点)：approve 后应调 MAIL provision 端点
    ///    实际开通邮箱并回填 mail_account_ref + provisioned_at（→ provisioned）。
    ///    当前骨架只置 status=approved·**不假接 MAIL**·provision 留下一步。
    pub async fn approve(
        &self,
        request_id: &str,
        approved_by: &str,
    ) -> Result<MailboxRequest, MailboxError> {
        if approved_by.trim().is_empty() {
            return Err(MailboxError::Validation(
                "approved_by must not be empty".into(),
            ));
        }
        let req = self.get_request(request_id).await?;
        if !req.status.can_transition_to(RequestStatus::Approved) {
            return Err(MailboxError::IllegalTransition {
                from: req.status.as_str().to_string(),
                to: RequestStatus::Approved.as_str().to_string(),
            });
        }
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {MAILBOX_SCHEMA}.mailbox_request
             SET status = 'approved', approved_by = $1, updated_at = $2
             WHERE request_id = $3 AND organization_id = $4"
        ))
        .bind(approved_by)
        .bind(now)
        .bind(request_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        // TODO(MAIL·待 codex-mail 确认 provision 端点)：此处调 MAIL provision → 回填
        //   mail_account_ref + provisioned_at + status=provisioned。当前不假接·留申请态 approved。
        self.get_request(request_id).await
    }

    /// 驳回申请（request.reject·pending/approved→rejected·填 approved_by 作处理人）。
    pub async fn reject(
        &self,
        request_id: &str,
        rejected_by: &str,
    ) -> Result<MailboxRequest, MailboxError> {
        let req = self.get_request(request_id).await?;
        if !req.status.can_transition_to(RequestStatus::Rejected) {
            return Err(MailboxError::IllegalTransition {
                from: req.status.as_str().to_string(),
                to: RequestStatus::Rejected.as_str().to_string(),
            });
        }
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {MAILBOX_SCHEMA}.mailbox_request
             SET status = 'rejected', approved_by = $1, updated_at = $2
             WHERE request_id = $3 AND organization_id = $4"
        ))
        .bind(rejected_by)
        .bind(now)
        .bind(request_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_request(request_id).await
    }

    /// 标记已开通（provision 回填入口·approved→provisioned·回填 mail_account_ref + provisioned_at）。
    ///
    /// 🔴 当前无 MAIL 实际对接·此方法为 provision 回调入口预留（codex-mail 确认端点后接线调用）。
    pub async fn mark_provisioned(
        &self,
        request_id: &str,
        mail_account_ref: &str,
    ) -> Result<MailboxRequest, MailboxError> {
        let req = self.get_request(request_id).await?;
        if !req.status.can_transition_to(RequestStatus::Provisioned) {
            return Err(MailboxError::IllegalTransition {
                from: req.status.as_str().to_string(),
                to: RequestStatus::Provisioned.as_str().to_string(),
            });
        }
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {MAILBOX_SCHEMA}.mailbox_request
             SET status = 'provisioned', mail_account_ref = $1, provisioned_at = $2, updated_at = $2
             WHERE request_id = $3 AND organization_id = $4"
        ))
        .bind(mail_account_ref)
        .bind(now)
        .bind(request_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_request(request_id).await
    }

    /// 列已开通账号（account.query·读·status=provisioned 的申请·组织内·开通时间倒序）。
    pub async fn list_accounts(&self, limit: i64) -> Result<Vec<MailboxRequest>, MailboxError> {
        let rows: Vec<RequestRow> = sqlx::query_as(&format!(
            "SELECT request_id, organization_id, requester_principal_id, desired_address, purpose,
                    status, approved_by, provisioned_at, mail_account_ref, created_at, updated_at
             FROM {MAILBOX_SCHEMA}.mailbox_request
             WHERE organization_id = $1 AND status = 'provisioned'
             ORDER BY provisioned_at DESC NULLS LAST LIMIT $2"
        ))
        .bind(&self.organization_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(RequestRow::into_domain).collect()
    }
}

#[derive(sqlx::FromRow)]
struct RequestRow {
    request_id: String,
    organization_id: String,
    requester_principal_id: String,
    desired_address: String,
    purpose: Option<String>,
    status: String,
    approved_by: Option<String>,
    provisioned_at: Option<DateTime<Utc>>,
    mail_account_ref: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl RequestRow {
    fn into_domain(self) -> Result<MailboxRequest, MailboxError> {
        Ok(MailboxRequest {
            request_id: self.request_id,
            organization_id: self.organization_id,
            requester_principal_id: self.requester_principal_id,
            desired_address: self.desired_address,
            purpose: self.purpose,
            status: RequestStatus::parse(&self.status)?,
            approved_by: self.approved_by,
            provisioned_at: self.provisioned_at,
            mail_account_ref: self.mail_account_ref,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_status_roundtrip() {
        for s in [
            RequestStatus::Pending,
            RequestStatus::Approved,
            RequestStatus::Provisioned,
            RequestStatus::Rejected,
        ] {
            assert_eq!(RequestStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(RequestStatus::parse("x").is_err());
    }

    #[test]
    fn request_status_machine() {
        use RequestStatus::*;
        assert!(Pending.can_transition_to(Approved));
        assert!(Pending.can_transition_to(Rejected));
        assert!(Approved.can_transition_to(Provisioned));
        // 批后撤销。
        assert!(Approved.can_transition_to(Rejected));
        // 非法。
        assert!(!Pending.can_transition_to(Provisioned));
        assert!(!Provisioned.can_transition_to(Approved));
        assert!(!Rejected.can_transition_to(Approved));
        assert!(!Provisioned.can_transition_to(Rejected));
        // 终态。
        assert!(Provisioned.is_terminal());
        assert!(Rejected.is_terminal());
        assert!(!Pending.is_terminal());
        assert!(!Approved.is_terminal());
    }
}
