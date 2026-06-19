use crate::address::MailAddress;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[cfg(feature = "schema")]
use schemars::JsonSchema;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MailAccountRequestStatus {
    Pending,
    Approved,
    Rejected,
    Withdrawn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MailAccountProvisioningStatus {
    NotStarted,
    InProgress,
    Succeeded,
    Failed { reason: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct MailAccountRequest {
    pub id: String,
    pub requester_principal_id: String,
    pub requested_local_part: String,
    pub requested_domain: String,
    pub purpose: String,
    pub status: MailAccountRequestStatus,
    pub approver_principal_id: Option<String>,
    pub approved_at: Option<DateTime<Utc>>,
    pub rejection_reason: Option<String>,
    pub provisioning_status: MailAccountProvisioningStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct MailAccountGrant {
    pub id: String,
    pub request_id: String,
    pub mailbox_address: MailAddress,
    pub quota_mb: u32,
    /// Capability strings, e.g. ["mail.read.self", "mail.send.internal"].
    pub capabilities: Vec<String>,
    pub granted_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct MailQuota {
    pub mailbox_address: MailAddress,
    pub quota_bytes: u64,
    pub used_bytes: u64,
    pub message_count: u64,
}
