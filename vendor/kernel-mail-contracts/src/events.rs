use crate::address::MailAddress;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[cfg(feature = "schema")]
use schemars::JsonSchema;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MailEvent {
    MessageReceived {
        mailbox_owner_principal_id: String,
        uid: u32,
        from: MailAddress,
        subject: String,
        snippet: String,
        received_at: DateTime<Utc>,
    },
    MessageSent {
        sender_principal_id: String,
        message_id: String,
        to: Vec<MailAddress>,
        sent_at: DateTime<Utc>,
        relay: String,
    },
    MessageDeleted {
        mailbox_owner_principal_id: String,
        uid: u32,
        deleted_at: DateTime<Utc>,
    },
    AccountRequested {
        request_id: String,
        requester_principal_id: String,
        requested_address: MailAddress,
    },
    AccountApproved {
        request_id: String,
        approver_principal_id: String,
    },
    AccountRejected {
        request_id: String,
        approver_principal_id: String,
        reason: String,
    },
    AccountProvisioned {
        request_id: String,
        mailbox_address: MailAddress,
        /// Opaque reference into the secret store — NOT the password itself.
        temporary_password_secret_ref: String,
    },
    AccountRevoked {
        grant_id: String,
        revoker_principal_id: String,
        reason: String,
    },
}
