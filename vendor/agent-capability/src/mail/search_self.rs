//! `mail.search.self` — search messages in a mailbox bound to the calling agent.
//!
//! # Policy
//! Same gating as [`super::read_self`]: the agent must own the mailbox.
//!
//! # Receipt
//! Produces a [`MailCapabilityReceipt`] with:
//! - `capability_id` = [`MailCapabilityId::SearchSelf`]
//! - `recipients` = `[mailbox]`
//! - `message_hash` = empty (search results are not content-hashed)

use chrono::Utc;
use kernel_mail_contracts::{
    MailAddress, MailCapabilityId, MailCapabilityReceipt, MailFolder, MailMessageSummary,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Input for `mail.search.self`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchSelfInput {
    pub mailbox: MailAddress,
    pub folder: MailFolder,
    /// Free-form search query (e.g. IMAP SEARCH criteria or a subject/body keyword).
    pub query: String,
}

/// Successful output for `mail.search.self`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchSelfOutput {
    pub receipt: MailCapabilityReceipt,
    pub results: Vec<MailMessageSummary>,
}

/// Policy decision for `mail.search.self`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchSelfPolicy {
    Allowed,
    Denied { reason: String },
}

/// Evaluate whether the agent may search `mailbox`.
pub fn evaluate_policy(
    agent_principal_id: &str,
    mailbox_owner_principal_id: &str,
) -> SearchSelfPolicy {
    if agent_principal_id == mailbox_owner_principal_id {
        SearchSelfPolicy::Allowed
    } else {
        SearchSelfPolicy::Denied {
            reason: format!(
                "agent '{}' does not own this mailbox; use mail.search.shared for shared mailboxes",
                agent_principal_id
            ),
        }
    }
}

/// Build a [`MailCapabilityReceipt`] for a successful self-mailbox search.
pub fn build_receipt(
    agent_principal_id: &str,
    mailbox: &MailAddress,
    query: &str,
) -> MailCapabilityReceipt {
    let now = Utc::now();
    let receipt_id = format!("mail_receipt_{:x}", {
        let mut h = Sha256::new();
        h.update(
            format!(
                "{}{}{}search_self",
                agent_principal_id,
                mailbox.address(),
                query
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
        capability_id: MailCapabilityId::SearchSelf,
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
            SearchSelfPolicy::Allowed
        );
    }

    #[test]
    fn policy_denied_for_non_owner() {
        assert!(matches!(
            evaluate_policy("agent-1", "agent-2"),
            SearchSelfPolicy::Denied { .. }
        ));
    }
}
