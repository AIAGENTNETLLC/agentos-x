use crate::address::MailAddress;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[cfg(feature = "schema")]
use schemars::JsonSchema;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct MailDraft {
    pub from: MailAddress,
    pub to: Vec<MailAddress>,
    pub cc: Vec<MailAddress>,
    pub bcc: Vec<MailAddress>,
    pub subject: String,
    pub body_text: Option<String>,
    pub body_html: Option<String>,
    /// Message-ID of the message being replied to.
    pub in_reply_to: Option<String>,
    /// Reference chain for threading.
    pub references: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct SentReceipt {
    pub message_id: String,
    pub queued_at: DateTime<Utc>,
    /// Relay name, e.g. "agentnet-mail-api", "mailcow-submission".
    pub relay: String,
}
