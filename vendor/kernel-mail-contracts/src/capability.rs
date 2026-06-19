use crate::address::MailAddress;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[cfg(feature = "schema")]
use schemars::JsonSchema;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MailCapabilityId {
    SendInternal,
    SendExternal,
    ReadSelf,
    ReadShared,
    SearchSelf,
    SearchShared,
    SubscribeEvents,
}

impl MailCapabilityId {
    pub fn as_str(&self) -> &'static str {
        match self {
            MailCapabilityId::SendInternal => "mail.send.internal",
            MailCapabilityId::SendExternal => "mail.send.external",
            MailCapabilityId::ReadSelf => "mail.read.self",
            MailCapabilityId::ReadShared => "mail.read.shared",
            MailCapabilityId::SearchSelf => "mail.search.self",
            MailCapabilityId::SearchShared => "mail.search.shared",
            MailCapabilityId::SubscribeEvents => "mail.subscribe.events",
        }
    }

    pub fn from_capability_str(s: &str) -> Option<Self> {
        match s {
            "mail.send.internal" => Some(MailCapabilityId::SendInternal),
            "mail.send.external" => Some(MailCapabilityId::SendExternal),
            "mail.read.self" => Some(MailCapabilityId::ReadSelf),
            "mail.read.shared" => Some(MailCapabilityId::ReadShared),
            "mail.search.self" => Some(MailCapabilityId::SearchSelf),
            "mail.search.shared" => Some(MailCapabilityId::SearchShared),
            "mail.subscribe.events" => Some(MailCapabilityId::SubscribeEvents),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct MailCapabilityReceipt {
    pub receipt_id: String,
    pub agent_principal_id: String,
    /// ID of the human grant that authorized this, if applicable.
    pub human_grant_id: Option<String>,
    /// ID of the admin grant that authorized shared mailbox access, if applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin_grant_id: Option<String>,
    /// The `principal_authorize_decisions.audit_id` that allowed this capability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorize_audit_id: Option<String>,
    /// The principal-authorize decision captured with the receipt, normally `allow`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorize_decision: Option<String>,
    /// External send second-confirmation receipt or prompt id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_confirmation_id: Option<String>,
    pub capability_id: MailCapabilityId,
    pub recipients: Vec<MailAddress>,
    /// SHA-256 of message_id + body.
    pub message_hash: String,
    pub timestamp: DateTime<Utc>,
    /// M2 receipt signature or digest envelope. Must not use the M1 placeholder.
    pub signature: String,
}
