//! `mail.send.external` — send mail to any recipient domain.
//!
//! # Policy
//! DENY by default.  An agent may only use this capability when a human principal has explicitly
//! granted access.  The grant is represented by a non-`None` `human_grant_id` on the input.
//! The handler enforces a "double-sign" requirement: if `human_grant_id` is absent, the
//! invocation is rejected before any I/O with the policy code `PolicyDeny`.
//!
//! # Receipt
//! Produces a [`MailCapabilityReceipt`] with:
//! - `capability_id` = [`MailCapabilityId::SendExternal`]
//! - `human_grant_id` = the grant that authorized the send (always `Some`)
//! - `recipients` = draft.to ++ draft.cc ++ draft.bcc
//! - `message_hash` = SHA-256 of `message_id || "\n" || body_text`

use chrono::Utc;
use kernel_mail_contracts::{
    MailAddress, MailCapabilityId, MailCapabilityReceipt, MailDraft, SentReceipt,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Input for `mail.send.external`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendExternalInput {
    /// The mailbox the agent is sending from.
    pub from_mailbox: MailAddress,
    pub draft: MailDraft,
    /// REQUIRED for external send: the human grant that authorizes this capability.
    /// `None` → the handler returns [`SendExternalPolicyResult::Denied`] immediately.
    pub human_grant_id: Option<String>,
}

/// Successful output for `mail.send.external`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendExternalOutput {
    pub receipt: MailCapabilityReceipt,
    pub sent: SentReceipt,
}

/// Policy decision for `mail.send.external`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendExternalPolicyResult {
    /// Allowed — human_grant_id is present.
    Allowed { grant_id: String },
    /// Denied — no human grant supplied.
    Denied { reason: String },
}

/// Evaluate whether the agent may use `mail.send.external`.
///
/// The only requirement checked here is the presence of `human_grant_id`.
/// Real implementations would also verify the grant against `kernel-policy` storage.
pub fn evaluate_policy(human_grant_id: Option<&str>) -> SendExternalPolicyResult {
    match human_grant_id {
        Some(id) if !id.trim().is_empty() => SendExternalPolicyResult::Allowed {
            grant_id: id.to_string(),
        },
        _ => SendExternalPolicyResult::Denied {
            reason: "mail.send.external requires an explicit human grant (human_grant_id); \
                     default policy is DENY for all agents"
                .to_string(),
        },
    }
}

/// Build a [`MailCapabilityReceipt`] for a successful external send.
pub fn build_receipt(
    agent_principal_id: &str,
    draft: &MailDraft,
    sent: &SentReceipt,
    grant_id: String,
) -> MailCapabilityReceipt {
    let recipients: Vec<MailAddress> = draft
        .to
        .iter()
        .chain(draft.cc.iter())
        .chain(draft.bcc.iter())
        .cloned()
        .collect();

    let body_text = draft.body_text.as_deref().unwrap_or("");
    let hash_input = format!("{}\n{}", sent.message_id, body_text);
    let mut hasher = Sha256::new();
    hasher.update(hash_input.as_bytes());
    let message_hash = format!("{:x}", hasher.finalize());

    let now = Utc::now();
    let receipt_id = format!("mail_receipt_{:x}", {
        let mut h = Sha256::new();
        h.update(
            format!(
                "{}{}{}ext",
                agent_principal_id,
                sent.message_id,
                now.timestamp_nanos_opt().unwrap_or(0)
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
        capability_id: MailCapabilityId::SendExternal,
        recipients,
        message_hash,
        timestamp: now,
        signature: format!("m2:sha256:{receipt_id}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_denied_without_grant() {
        assert_eq!(
            evaluate_policy(None),
            SendExternalPolicyResult::Denied {
                reason: "mail.send.external requires an explicit human grant (human_grant_id); \
                         default policy is DENY for all agents"
                    .to_string()
            }
        );
    }

    #[test]
    fn policy_denied_empty_grant() {
        assert!(matches!(
            evaluate_policy(Some("")),
            SendExternalPolicyResult::Denied { .. }
        ));
    }

    #[test]
    fn policy_allowed_with_grant() {
        assert!(matches!(
            evaluate_policy(Some("grant-99")),
            SendExternalPolicyResult::Allowed { .. }
        ));
    }
}
