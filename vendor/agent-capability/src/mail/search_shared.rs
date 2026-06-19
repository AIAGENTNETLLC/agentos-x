//! `mail.search.shared` — search messages in a shared/team mailbox.
//!
//! # Policy
//! DENY by default.  An enterprise OS admin must have granted the agent access to the specific
//! shared mailbox (same gating as [`super::read_shared`]).

use chrono::Utc;
use kernel_mail_contracts::{
    MailAddress, MailCapabilityId, MailCapabilityReceipt, MailFolder, MailMessageSummary,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Input for `mail.search.shared`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchSharedInput {
    pub mailbox: MailAddress,
    pub folder: MailFolder,
    pub query: String,
    /// Enterprise OS admin grant authorizing search on this shared mailbox.
    pub admin_grant_id: Option<String>,
}

/// Successful output for `mail.search.shared`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchSharedOutput {
    pub receipt: MailCapabilityReceipt,
    pub results: Vec<MailMessageSummary>,
}

/// Policy decision for `mail.search.shared`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchSharedPolicy {
    Allowed { grant_id: String },
    Denied { reason: String },
}

/// Evaluate whether the agent may search a shared mailbox.
pub fn evaluate_policy(admin_grant_id: Option<&str>) -> SearchSharedPolicy {
    match admin_grant_id {
        Some(id) if !id.trim().is_empty() => SearchSharedPolicy::Allowed {
            grant_id: id.to_string(),
        },
        _ => SearchSharedPolicy::Denied {
            reason:
                "mail.search.shared requires an enterprise OS admin grant; default policy is DENY"
                    .to_string(),
        },
    }
}

/// Build a [`MailCapabilityReceipt`] for a successful shared-mailbox search.
pub fn build_receipt(
    agent_principal_id: &str,
    mailbox: &MailAddress,
    query: &str,
    grant_id: String,
) -> MailCapabilityReceipt {
    let now = Utc::now();
    let receipt_id = format!("mail_receipt_{:x}", {
        let mut h = Sha256::new();
        h.update(
            format!(
                "{}{}{}search_shared",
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
        human_grant_id: Some(grant_id),
        admin_grant_id: None,
        authorize_audit_id: None,
        authorize_decision: None,
        second_confirmation_id: None,
        capability_id: MailCapabilityId::SearchShared,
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
    fn policy_denied_without_grant() {
        assert!(matches!(
            evaluate_policy(None),
            SearchSharedPolicy::Denied { .. }
        ));
    }

    #[test]
    fn policy_allowed_with_grant() {
        assert!(matches!(
            evaluate_policy(Some("admin-grant-2")),
            SearchSharedPolicy::Allowed { .. }
        ));
    }
}
