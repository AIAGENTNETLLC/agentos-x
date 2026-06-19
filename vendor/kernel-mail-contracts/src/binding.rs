use crate::address::MailAddress;
use serde::{Deserialize, Serialize};

#[cfg(feature = "schema")]
use schemars::JsonSchema;

/// M1 placeholder: maps an IM user to their Mailcow IMAP/SMTP credentials.
/// M2 will replace this with proper provisioning via the control plane.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct MailboxCredentialBinding {
    pub im_user_id: String,
    pub mailbox_address: MailAddress,
    pub imap_host: String,
    pub imap_port: u16,
    pub smtp_host: String,
    pub smtp_port: u16,
    /// Opaque reference into the secret store — NOT the password itself.
    pub credential_ref: String,
}
