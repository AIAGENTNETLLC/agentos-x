//! `mail.read.self` — read a single mail message from a mailbox bound to the calling agent.
//!
//! # Policy
//! Agents may read mailboxes bound to themselves.  The `agent_principal_id` must match the
//! `mailbox_owner_principal_id` (looked up from `kernel-principal` in production; passed as a
//! parameter here for testability).
//!
//! # Receipt
//! Produces a [`MailCapabilityReceipt`] with:
//! - `capability_id` = [`MailCapabilityId::ReadSelf`]
//! - `recipients` = `[mailbox]` (the mailbox being read)
//! - `message_hash` = empty string (read operations do not hash message content for privacy)

use chrono::Utc;
use kernel_mail_contracts::{
    MailAddress, MailCapabilityId, MailCapabilityReceipt, MailFolder, MailMessage,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Input for `mail.read.self`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadSelfInput {
    pub mailbox: MailAddress,
    pub folder: MailFolder,
    /// IMAP UID of the message to fetch.
    pub uid: u32,
}

/// Successful output for `mail.read.self`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadSelfOutput {
    pub receipt: MailCapabilityReceipt,
    pub message: MailMessage,
}

/// Policy decision for `mail.read.self`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadSelfPolicy {
    Allowed,
    Denied { reason: String },
}

/// Evaluate whether the agent may read `mailbox`.
pub fn evaluate_policy(
    agent_principal_id: &str,
    mailbox_owner_principal_id: &str,
) -> ReadSelfPolicy {
    if agent_principal_id == mailbox_owner_principal_id {
        ReadSelfPolicy::Allowed
    } else {
        ReadSelfPolicy::Denied {
            reason: format!(
                "agent '{}' is not the owner of this mailbox; use mail.read.shared for shared mailboxes",
                agent_principal_id
            ),
        }
    }
}

/// Build a [`MailCapabilityReceipt`] for a successful read.
pub fn build_receipt(
    agent_principal_id: &str,
    mailbox: &MailAddress,
    uid: u32,
) -> MailCapabilityReceipt {
    let now = Utc::now();
    let receipt_id = format!("mail_receipt_{:x}", {
        let mut h = Sha256::new();
        h.update(
            format!(
                "{}{}{}read_self",
                agent_principal_id,
                mailbox.address(),
                uid
            )
            .as_bytes(),
        );
        let r = h.finalize();
        u64::from_be_bytes([r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7]])
    });

    MailCapabilityReceipt {
        receipt_id: receipt_id.clone(),
        agent_principal_id: agent_principal_id.to_string(),
        human_grant_id: None,
        admin_grant_id: None,
        authorize_audit_id: None,
        authorize_decision: None,
        second_confirmation_id: None,
        capability_id: MailCapabilityId::ReadSelf,
        recipients: vec![mailbox.clone()],
        message_hash: String::new(),
        timestamp: now,
        signature: format!("m2:sha256:{receipt_id}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_allowed_for_owner() {
        assert_eq!(
            evaluate_policy("agent-1", "agent-1"),
            ReadSelfPolicy::Allowed
        );
    }

    #[test]
    fn policy_denied_for_non_owner() {
        assert!(matches!(
            evaluate_policy("agent-1", "agent-2"),
            ReadSelfPolicy::Denied { .. }
        ));
    }
}
