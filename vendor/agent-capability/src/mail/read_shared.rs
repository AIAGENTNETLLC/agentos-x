//! `mail.read.shared` — read a single mail message from a shared/team mailbox.
//!
//! # Policy
//! DENY by default.  An enterprise OS admin must have granted the agent access to the specific
//! shared mailbox via `kernel-policy`.  The grant is represented here by a non-`None`
//! `admin_grant_id` on the input.
//!
//! # Receipt
//! Produces a [`MailCapabilityReceipt`] with:
//! - `capability_id` = [`MailCapabilityId::ReadShared`]
//! - `recipients` = `[mailbox]`
//! - `human_grant_id` = the admin grant ID

use chrono::Utc;
use kernel_mail_contracts::{
    MailAddress, MailCapabilityId, MailCapabilityReceipt, MailFolder, MailMessage,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Input for `mail.read.shared`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadSharedInput {
    pub mailbox: MailAddress,
    pub folder: MailFolder,
    pub uid: u32,
    /// Enterprise OS admin grant that authorizes access to this shared mailbox.
    /// `None` → DENY.
    pub admin_grant_id: Option<String>,
}

/// Successful output for `mail.read.shared`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadSharedOutput {
    pub receipt: MailCapabilityReceipt,
    pub message: MailMessage,
}

/// Policy decision for `mail.read.shared`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadSharedPolicy {
    Allowed { grant_id: String },
    Denied { reason: String },
}

/// Evaluate whether the agent may read a shared mailbox.
pub fn evaluate_policy(admin_grant_id: Option<&str>) -> ReadSharedPolicy {
    match admin_grant_id {
        Some(id) if !id.trim().is_empty() => ReadSharedPolicy::Allowed {
            grant_id: id.to_string(),
        },
        _ => ReadSharedPolicy::Denied {
            reason:
                "mail.read.shared requires an enterprise OS admin grant; default policy is DENY"
                    .to_string(),
        },
    }
}

/// Build a [`MailCapabilityReceipt`] for a successful shared-mailbox read.
pub fn build_receipt(
    agent_principal_id: &str,
    mailbox: &MailAddress,
    uid: u32,
    grant_id: String,
) -> MailCapabilityReceipt {
    let now = Utc::now();
    let receipt_id = format!("mail_receipt_{:x}", {
        let mut h = Sha256::new();
        h.update(
            format!(
                "{}{}{}read_shared",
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
        human_grant_id: Some(grant_id),
        admin_grant_id: None,
        authorize_audit_id: None,
        authorize_decision: None,
        second_confirmation_id: None,
        capability_id: MailCapabilityId::ReadShared,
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
            ReadSharedPolicy::Denied { .. }
        ));
    }

    #[test]
    fn policy_allowed_with_grant() {
        assert!(matches!(
            evaluate_policy(Some("admin-grant-1")),
            ReadSharedPolicy::Allowed { .. }
        ));
    }
}
