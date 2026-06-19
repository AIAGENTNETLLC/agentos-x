use crate::address::MailAddress;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[cfg(feature = "schema")]
use schemars::JsonSchema;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct MailFlags {
    pub seen: bool,
    pub answered: bool,
    pub flagged: bool,
    pub deleted: bool,
    pub draft: bool,
}

impl Default for MailFlags {
    fn default() -> Self {
        Self {
            seen: false,
            answered: false,
            flagged: false,
            deleted: false,
            draft: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MailFolder {
    Inbox,
    Sent,
    Drafts,
    Trash,
    Junk,
    Archive,
    Custom(String),
}

impl MailFolder {
    pub fn as_str(&self) -> &str {
        match self {
            MailFolder::Inbox => "INBOX",
            MailFolder::Sent => "Sent",
            MailFolder::Drafts => "Drafts",
            MailFolder::Trash => "Trash",
            MailFolder::Junk => "Junk",
            MailFolder::Archive => "Archive",
            MailFolder::Custom(s) => s.as_str(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct MailAttachment {
    pub filename: String,
    pub content_type: String,
    pub size_bytes: u64,
    pub content_id: Option<String>,
    /// "inline" or "attachment"
    pub content_disposition: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct MailMessageSummary {
    pub uid: u32,
    pub folder: String,
    pub from: MailAddress,
    pub to: Vec<MailAddress>,
    pub subject: String,
    pub snippet: String,
    pub received_at: DateTime<Utc>,
    pub flags: MailFlags,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct MailMessage {
    pub summary: MailMessageSummary,
    pub headers: serde_json::Value,
    pub body_text: Option<String>,
    pub body_html: Option<String>,
    pub attachments: Vec<MailAttachment>,
}
