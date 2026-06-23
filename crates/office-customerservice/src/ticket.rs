//! 工单（ticket）+ 工单消息（ticket_message）+ 客服域统一错误 + schema 常量。
//!
//! 工单状态机：new → open → pending → resolved → closed；
//! resolved → open（重开合法·客户回访 / 未真正解决）；closed 为终态。
//! 优先级：low / normal / high / urgent。渠道：im / email / manual。
//! 组织号取自 [`InstanceContext`]（实例级常量），不做跨租户 WHERE 过滤。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use office_suite_core::InstanceContext;

/// 客服专用 PG schema 名（与 hr/recruiting/office/fapiao/gating/memory 隔离）。
pub const CUSTOMERSERVICE_SCHEMA: &str = "customerservice";

/// 客服领域统一错误。
#[derive(Debug, Error)]
pub enum CustomerServiceError {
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

/// 工单状态机。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketStatus {
    /// 新建（未受理）。
    New,
    /// 受理中（处理人已认领）。
    Open,
    /// 等待中（待客户回复 / 待第三方）。
    Pending,
    /// 已解决（待确认 / 待关闭）。
    Resolved,
    /// 已关闭（终态）。
    Closed,
}

impl TicketStatus {
    /// 落库字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Open => "open",
            Self::Pending => "pending",
            Self::Resolved => "resolved",
            Self::Closed => "closed",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Result<Self, CustomerServiceError> {
        match s {
            "new" => Ok(Self::New),
            "open" => Ok(Self::Open),
            "pending" => Ok(Self::Pending),
            "resolved" => Ok(Self::Resolved),
            "closed" => Ok(Self::Closed),
            other => Err(CustomerServiceError::InvalidEnum {
                field: "ticket_status",
                value: other.to_string(),
            }),
        }
    }

    /// 是否终态。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Closed)
    }

    /// 合法流转：
    /// new→open·open↔pending·open→resolved·pending→resolved·resolved→open(重开)·resolved→closed·
    /// {new,open,pending,resolved}→closed。
    pub fn can_transition_to(&self, to: TicketStatus) -> bool {
        use TicketStatus::*;
        matches!(
            (self, to),
            (New, Open)
                | (Open, Pending)
                | (Pending, Open)
                | (Open, Resolved)
                | (Pending, Resolved)
                | (Resolved, Open) // 重开
                | (New, Closed)
                | (Open, Closed)
                | (Pending, Closed)
                | (Resolved, Closed)
        )
    }
}

/// 工单优先级。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketPriority {
    Low,
    Normal,
    High,
    Urgent,
}

impl TicketPriority {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
            Self::Urgent => "urgent",
        }
    }

    pub fn parse(s: &str) -> Result<Self, CustomerServiceError> {
        match s {
            "low" => Ok(Self::Low),
            "normal" => Ok(Self::Normal),
            "high" => Ok(Self::High),
            "urgent" => Ok(Self::Urgent),
            other => Err(CustomerServiceError::InvalidEnum {
                field: "ticket_priority",
                value: other.to_string(),
            }),
        }
    }
}

/// 工单渠道。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketChannel {
    /// IM 会话（M5 自动建单·当前手工标记）。
    Im,
    /// 邮件。
    Email,
    /// 手工录入（骨架全链默认）。
    Manual,
}

impl TicketChannel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Im => "im",
            Self::Email => "email",
            Self::Manual => "manual",
        }
    }

    pub fn parse(s: &str) -> Result<Self, CustomerServiceError> {
        match s {
            "im" => Ok(Self::Im),
            "email" => Ok(Self::Email),
            "manual" => Ok(Self::Manual),
            other => Err(CustomerServiceError::InvalidEnum {
                field: "ticket_channel",
                value: other.to_string(),
            }),
        }
    }
}

/// 消息方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageDirection {
    /// 客户 → 客服。
    Inbound,
    /// 客服 → 客户（respond·对外发声）。
    Outbound,
}

impl MessageDirection {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Inbound => "inbound",
            Self::Outbound => "outbound",
        }
    }

    pub fn parse(s: &str) -> Result<Self, CustomerServiceError> {
        match s {
            "inbound" => Ok(Self::Inbound),
            "outbound" => Ok(Self::Outbound),
            other => Err(CustomerServiceError::InvalidEnum {
                field: "message_direction",
                value: other.to_string(),
            }),
        }
    }
}

/// 工单。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ticket {
    pub ticket_id: String,
    pub organization_id: String,
    /// 软关联客户（可空·无强 FK 约束生命周期）。
    pub customer_id: Option<String>,
    pub channel: TicketChannel,
    pub subject: String,
    pub status: TicketStatus,
    pub priority: TicketPriority,
    pub assignee_principal_id: Option<String>,
    /// IM 会话地址（可空·M5 自动建单时填）。
    pub source_ref: Option<String>,
    pub sla_due_at: Option<DateTime<Utc>>,
    pub first_response_at: Option<DateTime<Utc>>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 工单消息（一条往来记录）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TicketMessage {
    pub message_id: String,
    pub organization_id: String,
    pub ticket_id: String,
    pub author_principal_id: String,
    pub direction: MessageDirection,
    pub body: String,
    pub created_at: DateTime<Utc>,
}

/// 工单 store（含工单消息·同 schema）。
#[derive(Clone)]
pub struct TicketStore {
    pool: PgPool,
    organization_id: String,
}

impl TicketStore {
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

    /// 幂等建 ticket + ticket_message 表（customer 表由 CustomerStore 先建·SET NULL FK 软关联）。
    pub async fn ensure_schema(&self) -> Result<(), CustomerServiceError> {
        sqlx::query(&format!(
            "CREATE SCHEMA IF NOT EXISTS {CUSTOMERSERVICE_SCHEMA}"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {CUSTOMERSERVICE_SCHEMA}.ticket (
                ticket_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                customer_id TEXT,
                channel TEXT NOT NULL DEFAULT 'manual',
                subject TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'new',
                priority TEXT NOT NULL DEFAULT 'normal',
                assignee_principal_id TEXT,
                source_ref TEXT,
                sla_due_at TIMESTAMPTZ,
                first_response_at TIMESTAMPTZ,
                resolved_at TIMESTAMPTZ,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_customerservice_ticket_status
                ON {CUSTOMERSERVICE_SCHEMA}.ticket (organization_id, status, created_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_customerservice_ticket_sla
                ON {CUSTOMERSERVICE_SCHEMA}.ticket (organization_id, status, sla_due_at)"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {CUSTOMERSERVICE_SCHEMA}.ticket_message (
                message_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                ticket_id TEXT NOT NULL REFERENCES {CUSTOMERSERVICE_SCHEMA}.ticket(ticket_id) ON DELETE CASCADE,
                author_principal_id TEXT NOT NULL,
                direction TEXT NOT NULL,
                body TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_customerservice_message_ticket
                ON {CUSTOMERSERVICE_SCHEMA}.ticket_message (organization_id, ticket_id, created_at)"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 建工单（ticket.create）：起 new。
    ///
    /// 🔴 TODO(IM·M5)：channel=im 时应由 IM 会话事件自动触发建单并回填 source_ref；
    /// 当前骨架只支持手工传 channel/source_ref，不订阅 IM 事件、不自动建单。
    #[allow(clippy::too_many_arguments)]
    pub async fn create_ticket(
        &self,
        subject: &str,
        customer_id: Option<&str>,
        channel: TicketChannel,
        priority: TicketPriority,
        source_ref: Option<&str>,
        sla_due_at: Option<DateTime<Utc>>,
    ) -> Result<Ticket, CustomerServiceError> {
        if subject.trim().is_empty() {
            return Err(CustomerServiceError::Validation(
                "subject must not be empty".into(),
            ));
        }
        let now = Utc::now();
        let ticket_id = format!("tkt-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {CUSTOMERSERVICE_SCHEMA}.ticket
                (ticket_id, organization_id, customer_id, channel, subject, status, priority,
                 assignee_principal_id, source_ref, sla_due_at, first_response_at, resolved_at,
                 created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,'new',$6,NULL,$7,$8,NULL,NULL,$9,$9)"
        ))
        .bind(&ticket_id)
        .bind(&self.organization_id)
        .bind(customer_id)
        .bind(channel.as_str())
        .bind(subject)
        .bind(priority.as_str())
        .bind(source_ref)
        .bind(sla_due_at)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_ticket(&ticket_id).await
    }

    /// 读工单。
    pub async fn get_ticket(&self, ticket_id: &str) -> Result<Ticket, CustomerServiceError> {
        let row: Option<TicketRow> = sqlx::query_as(&format!(
            "SELECT ticket_id, organization_id, customer_id, channel, subject, status, priority,
                    assignee_principal_id, source_ref, sla_due_at, first_response_at, resolved_at,
                    created_at, updated_at
             FROM {CUSTOMERSERVICE_SCHEMA}.ticket
             WHERE ticket_id = $1 AND organization_id = $2"
        ))
        .bind(ticket_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| CustomerServiceError::NotFound(ticket_id.to_string()))?
            .into_domain()
    }

    /// 列工单（按状态可选过滤·组织内·创建倒序）。
    pub async fn list_tickets(
        &self,
        status: Option<TicketStatus>,
        limit: i64,
    ) -> Result<Vec<Ticket>, CustomerServiceError> {
        let rows: Vec<TicketRow> = match status {
            Some(st) => {
                sqlx::query_as(&format!(
                    "SELECT ticket_id, organization_id, customer_id, channel, subject, status, priority,
                            assignee_principal_id, source_ref, sla_due_at, first_response_at, resolved_at,
                            created_at, updated_at
                     FROM {CUSTOMERSERVICE_SCHEMA}.ticket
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
                    "SELECT ticket_id, organization_id, customer_id, channel, subject, status, priority,
                            assignee_principal_id, source_ref, sla_due_at, first_response_at, resolved_at,
                            created_at, updated_at
                     FROM {CUSTOMERSERVICE_SCHEMA}.ticket
                     WHERE organization_id = $1
                     ORDER BY created_at DESC LIMIT $2"
                ))
                .bind(&self.organization_id)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.into_iter().map(TicketRow::into_domain).collect()
    }

    /// 分派工单（ticket.assign）：设 assignee·若 new 则自动 open（认领）。
    pub async fn assign(
        &self,
        ticket_id: &str,
        assignee_principal_id: &str,
    ) -> Result<Ticket, CustomerServiceError> {
        if assignee_principal_id.trim().is_empty() {
            return Err(CustomerServiceError::Validation(
                "assignee_principal_id must not be empty".into(),
            ));
        }
        let ticket = self.get_ticket(ticket_id).await?;
        if ticket.status.is_terminal() {
            return Err(CustomerServiceError::Validation(format!(
                "cannot assign closed ticket {ticket_id}"
            )));
        }
        // new → open（认领即受理）；其余状态保持。
        let new_status = if ticket.status == TicketStatus::New {
            TicketStatus::Open
        } else {
            ticket.status
        };
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {CUSTOMERSERVICE_SCHEMA}.ticket
             SET assignee_principal_id = $1, status = $2, updated_at = $3
             WHERE ticket_id = $4 AND organization_id = $5"
        ))
        .bind(assignee_principal_id)
        .bind(new_status.as_str())
        .bind(now)
        .bind(ticket_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_ticket(ticket_id).await
    }

    /// 通用状态流转（escalate / close 内部用·校合法跳变）。
    async fn set_status(
        &self,
        ticket_id: &str,
        to: TicketStatus,
    ) -> Result<Ticket, CustomerServiceError> {
        let ticket = self.get_ticket(ticket_id).await?;
        if !ticket.status.can_transition_to(to) {
            return Err(CustomerServiceError::IllegalTransition {
                from: ticket.status.as_str().to_string(),
                to: to.as_str().to_string(),
            });
        }
        let now = Utc::now();
        // resolved 落 resolved_at；离开 resolved（重开）清空。
        let resolved_at = if to == TicketStatus::Resolved {
            Some(now)
        } else if to == TicketStatus::Open {
            None
        } else {
            ticket.resolved_at
        };
        sqlx::query(&format!(
            "UPDATE {CUSTOMERSERVICE_SCHEMA}.ticket
             SET status = $1, resolved_at = $2, updated_at = $3
             WHERE ticket_id = $4 AND organization_id = $5"
        ))
        .bind(to.as_str())
        .bind(resolved_at)
        .bind(now)
        .bind(ticket_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_ticket(ticket_id).await
    }

    /// 升级工单（ticket.escalate）：拉高优先级（不降级）·状态保持。
    pub async fn escalate(
        &self,
        ticket_id: &str,
        priority: TicketPriority,
    ) -> Result<Ticket, CustomerServiceError> {
        let ticket = self.get_ticket(ticket_id).await?;
        if ticket.status.is_terminal() {
            return Err(CustomerServiceError::Validation(format!(
                "cannot escalate closed ticket {ticket_id}"
            )));
        }
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {CUSTOMERSERVICE_SCHEMA}.ticket
             SET priority = $1, updated_at = $2
             WHERE ticket_id = $3 AND organization_id = $4"
        ))
        .bind(priority.as_str())
        .bind(now)
        .bind(ticket_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_ticket(ticket_id).await
    }

    /// 标记解决（escalate 的孪生·resolved）。
    pub async fn mark_resolved(&self, ticket_id: &str) -> Result<Ticket, CustomerServiceError> {
        self.set_status(ticket_id, TicketStatus::Resolved).await
    }

    /// 关闭工单（ticket.close）：→ closed（终态）。
    pub async fn close(&self, ticket_id: &str) -> Result<Ticket, CustomerServiceError> {
        self.set_status(ticket_id, TicketStatus::Closed).await
    }

    /// 显式状态流转（query.action=set_status / escalate 的 resolve/reopen 入口·公开给 dispatch）。
    pub async fn transition(
        &self,
        ticket_id: &str,
        to: TicketStatus,
    ) -> Result<Ticket, CustomerServiceError> {
        self.set_status(ticket_id, to).await
    }

    /// 工单响应（ticket.respond·approval_required·对客户发声）。
    ///
    /// 落一条 outbound ticket_message·首次 outbound 回填 first_response_at·若 new 则自动 open。
    ///
    /// 🔴 TODO(IM·M5)：channel=im 时本响应应经 IM 发送给客户（依赖 IM 对接）；
    /// 当前骨架只落 ticket_message 一行（manual 全链），**不做 IM/email 实际投递**——诚实标。
    pub async fn respond(
        &self,
        ticket_id: &str,
        author_principal_id: &str,
        body: &str,
    ) -> Result<TicketMessage, CustomerServiceError> {
        if body.trim().is_empty() {
            return Err(CustomerServiceError::Validation(
                "body must not be empty".into(),
            ));
        }
        if author_principal_id.trim().is_empty() {
            return Err(CustomerServiceError::Validation(
                "author_principal_id must not be empty".into(),
            ));
        }
        let ticket = self.get_ticket(ticket_id).await?;
        if ticket.status.is_terminal() {
            return Err(CustomerServiceError::Validation(format!(
                "cannot respond to closed ticket {ticket_id}"
            )));
        }
        let msg = self
            .append_message(
                ticket_id,
                author_principal_id,
                MessageDirection::Outbound,
                body,
            )
            .await?;
        // 首次 outbound 回填 first_response_at；new → open。
        let now = Utc::now();
        let new_status = if ticket.status == TicketStatus::New {
            TicketStatus::Open.as_str()
        } else {
            ticket.status.as_str()
        };
        sqlx::query(&format!(
            "UPDATE {CUSTOMERSERVICE_SCHEMA}.ticket
             SET first_response_at = COALESCE(first_response_at, $1),
                 status = $2, updated_at = $1
             WHERE ticket_id = $3 AND organization_id = $4"
        ))
        .bind(now)
        .bind(new_status)
        .bind(ticket_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        // TODO(IM·M5)：channel=im → 经 IM 投递 body 给 source_ref 会话（当前仅落库）。
        Ok(msg)
    }

    /// 记录一条工单消息（inbound 客户来信 / outbound 客服响应·内部 + 公开）。
    pub async fn append_message(
        &self,
        ticket_id: &str,
        author_principal_id: &str,
        direction: MessageDirection,
        body: &str,
    ) -> Result<TicketMessage, CustomerServiceError> {
        let now = Utc::now();
        let message_id = format!("tmsg-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {CUSTOMERSERVICE_SCHEMA}.ticket_message
                (message_id, organization_id, ticket_id, author_principal_id, direction, body, created_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7)"
        ))
        .bind(&message_id)
        .bind(&self.organization_id)
        .bind(ticket_id)
        .bind(author_principal_id)
        .bind(direction.as_str())
        .bind(body)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(TicketMessage {
            message_id,
            organization_id: self.organization_id.clone(),
            ticket_id: ticket_id.to_string(),
            author_principal_id: author_principal_id.to_string(),
            direction,
            body: body.to_string(),
            created_at: now,
        })
    }

    /// 列工单消息（时间正序）。
    pub async fn list_messages(
        &self,
        ticket_id: &str,
        limit: i64,
    ) -> Result<Vec<TicketMessage>, CustomerServiceError> {
        let rows: Vec<TicketMessageRow> = sqlx::query_as(&format!(
            "SELECT message_id, organization_id, ticket_id, author_principal_id, direction, body, created_at
             FROM {CUSTOMERSERVICE_SCHEMA}.ticket_message
             WHERE organization_id = $1 AND ticket_id = $2
             ORDER BY created_at ASC LIMIT $3"
        ))
        .bind(&self.organization_id)
        .bind(ticket_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(TicketMessageRow::into_domain).collect()
    }

    /// SLA 扫描（sla.scan·读）：列 sla_due_at 已过期且未关闭/未解决的工单（逾期风险）。
    pub async fn scan_sla_breached(
        &self,
        now: DateTime<Utc>,
        limit: i64,
    ) -> Result<Vec<Ticket>, CustomerServiceError> {
        let rows: Vec<TicketRow> = sqlx::query_as(&format!(
            "SELECT ticket_id, organization_id, customer_id, channel, subject, status, priority,
                    assignee_principal_id, source_ref, sla_due_at, first_response_at, resolved_at,
                    created_at, updated_at
             FROM {CUSTOMERSERVICE_SCHEMA}.ticket
             WHERE organization_id = $1
               AND sla_due_at IS NOT NULL
               AND sla_due_at < $2
               AND status NOT IN ('resolved','closed')
             ORDER BY sla_due_at ASC LIMIT $3"
        ))
        .bind(&self.organization_id)
        .bind(now)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(TicketRow::into_domain).collect()
    }
}

#[derive(sqlx::FromRow)]
struct TicketRow {
    ticket_id: String,
    organization_id: String,
    customer_id: Option<String>,
    channel: String,
    subject: String,
    status: String,
    priority: String,
    assignee_principal_id: Option<String>,
    source_ref: Option<String>,
    sla_due_at: Option<DateTime<Utc>>,
    first_response_at: Option<DateTime<Utc>>,
    resolved_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl TicketRow {
    fn into_domain(self) -> Result<Ticket, CustomerServiceError> {
        Ok(Ticket {
            ticket_id: self.ticket_id,
            organization_id: self.organization_id,
            customer_id: self.customer_id,
            channel: TicketChannel::parse(&self.channel)?,
            subject: self.subject,
            status: TicketStatus::parse(&self.status)?,
            priority: TicketPriority::parse(&self.priority)?,
            assignee_principal_id: self.assignee_principal_id,
            source_ref: self.source_ref,
            sla_due_at: self.sla_due_at,
            first_response_at: self.first_response_at,
            resolved_at: self.resolved_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct TicketMessageRow {
    message_id: String,
    organization_id: String,
    ticket_id: String,
    author_principal_id: String,
    direction: String,
    body: String,
    created_at: DateTime<Utc>,
}

impl TicketMessageRow {
    fn into_domain(self) -> Result<TicketMessage, CustomerServiceError> {
        Ok(TicketMessage {
            message_id: self.message_id,
            organization_id: self.organization_id,
            ticket_id: self.ticket_id,
            author_principal_id: self.author_principal_id,
            direction: MessageDirection::parse(&self.direction)?,
            body: self.body,
            created_at: self.created_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticket_status_roundtrip() {
        for s in [
            TicketStatus::New,
            TicketStatus::Open,
            TicketStatus::Pending,
            TicketStatus::Resolved,
            TicketStatus::Closed,
        ] {
            assert_eq!(TicketStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(TicketStatus::parse("x").is_err());
    }

    #[test]
    fn ticket_status_machine() {
        use TicketStatus::*;
        assert!(New.can_transition_to(Open));
        assert!(Open.can_transition_to(Pending));
        assert!(Pending.can_transition_to(Open));
        assert!(Open.can_transition_to(Resolved));
        assert!(Pending.can_transition_to(Resolved));
        // 重开：resolved → open。
        assert!(Resolved.can_transition_to(Open));
        assert!(Resolved.can_transition_to(Closed));
        assert!(New.can_transition_to(Closed));
        assert!(Open.can_transition_to(Closed));
        // 非法。
        assert!(!New.can_transition_to(Pending));
        assert!(!New.can_transition_to(Resolved));
        assert!(!Closed.can_transition_to(Open));
        assert!(!Open.can_transition_to(New));
        assert!(!Resolved.can_transition_to(Pending));
        // 终态。
        assert!(Closed.is_terminal());
        assert!(!New.is_terminal());
        assert!(!Resolved.is_terminal());
    }

    #[test]
    fn priority_channel_direction_roundtrip() {
        for p in [
            TicketPriority::Low,
            TicketPriority::Normal,
            TicketPriority::High,
            TicketPriority::Urgent,
        ] {
            assert_eq!(TicketPriority::parse(p.as_str()).unwrap(), p);
        }
        assert!(TicketPriority::parse("x").is_err());
        for c in [TicketChannel::Im, TicketChannel::Email, TicketChannel::Manual] {
            assert_eq!(TicketChannel::parse(c.as_str()).unwrap(), c);
        }
        assert!(TicketChannel::parse("x").is_err());
        for d in [MessageDirection::Inbound, MessageDirection::Outbound] {
            assert_eq!(MessageDirection::parse(d.as_str()).unwrap(), d);
        }
        assert!(MessageDirection::parse("x").is_err());
    }
}
