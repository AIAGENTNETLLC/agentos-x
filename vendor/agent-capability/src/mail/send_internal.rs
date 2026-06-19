//! `mail.send.internal` — send mail where all recipients are `@aiagentnet.cloud`.
//!
//! # Policy
//! An agent has this capability by default **if** the `from_mailbox` is bound to the agent
//! (checked via `agent_principal_id` matching the mailbox owner) OR a human grantor has
//! explicitly delegated.  All recipients (`to` + `cc` + `bcc`) must belong to the internal
//! `aiagentnet.cloud` domain; the handler rejects any external address before queuing.
//!
//! # Receipt
//! Produces a [`MailCapabilityReceipt`] with:
//! - `capability_id` = [`MailCapabilityId::SendInternal`]
//! - `recipients` = draft.to ++ draft.cc ++ draft.bcc
//! - `message_hash` = SHA-256 of `message_id || "\n" || body_text`

use chrono::Utc;
use kernel_mail_contracts::{
    MailAddress, MailCapabilityId, MailCapabilityReceipt, MailDraft, SentReceipt,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const INTERNAL_DOMAIN: &str = "aiagentnet.cloud";

/// Input for `mail.send.internal`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendInternalInput {
    /// The mailbox the agent is sending from; must be bound to `agent_principal_id`.
    pub from_mailbox: MailAddress,
    pub draft: MailDraft,
    /// Human-grantor delegation ID — required when the agent is NOT the mailbox owner.
    pub human_grant_id: Option<String>,
}

/// Successful output for `mail.send.internal`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendInternalOutput {
    pub receipt: MailCapabilityReceipt,
    pub sent: SentReceipt,
}

/// Policy decision for `mail.send.internal`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendInternalPolicy {
    /// Allowed — the agent owns the mailbox.
    OwnedMailbox,
    /// Allowed — a human grantor delegated.
    DelegatedByHuman { grant_id: String },
    /// Denied — agent does not own the mailbox and has no delegation.
    Denied { reason: String },
}

/// Evaluate whether an agent may send from `from_mailbox`.
///
/// `mailbox_owner_principal_id` would come from a real `kernel-principal` lookup in production.
/// Here we pass it as a parameter so callers can integrate with whatever principal store they use.
pub fn evaluate_policy(
    agent_principal_id: &str,
    mailbox_owner_principal_id: &str,
    human_grant_id: Option<&str>,
) -> SendInternalPolicy {
    if agent_principal_id == mailbox_owner_principal_id {
        return SendInternalPolicy::OwnedMailbox;
    }
    if let Some(grant_id) = human_grant_id {
        return SendInternalPolicy::DelegatedByHuman {
            grant_id: grant_id.to_string(),
        };
    }
    SendInternalPolicy::Denied {
        reason: "agent is not the mailbox owner and no human delegation grant was provided"
            .to_string(),
    }
}

/// Validate that every recipient in `draft` is internal (`@aiagentnet.cloud`).
pub fn validate_internal_recipients(draft: &MailDraft) -> Result<(), String> {
    let all: Vec<&MailAddress> = draft
        .to
        .iter()
        .chain(draft.cc.iter())
        .chain(draft.bcc.iter())
        .collect();
    for addr in &all {
        if addr.domain != INTERNAL_DOMAIN {
            return Err(format!(
                "recipient '{}' is not in internal domain '{}'; use mail.send.external",
                addr.address(),
                INTERNAL_DOMAIN
            ));
        }
    }
    if all.is_empty() {
        return Err("draft must have at least one recipient".to_string());
    }
    Ok(())
}

/// Build a [`MailCapabilityReceipt`] for a successful internal send.
pub fn build_receipt(
    agent_principal_id: &str,
    draft: &MailDraft,
    sent: &SentReceipt,
    human_grant_id: Option<String>,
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
                "{}{}{}",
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
        human_grant_id,
        admin_grant_id: None,
        authorize_audit_id: None,
        authorize_decision: None,
        second_confirmation_id: None,
        capability_id: MailCapabilityId::SendInternal,
        recipients,
        message_hash,
        timestamp: now,
        signature: format!("m2:sha256:{receipt_id}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn internal_addr(local: &str) -> MailAddress {
        MailAddress::new(local, INTERNAL_DOMAIN)
    }

    #[test]
    fn policy_owned_mailbox() {
        let result = evaluate_policy("agent-1", "agent-1", None);
        assert_eq!(result, SendInternalPolicy::OwnedMailbox);
    }

    #[test]
    fn policy_delegation() {
        let result = evaluate_policy("agent-1", "agent-2", Some("grant-42"));
        assert!(matches!(
            result,
            SendInternalPolicy::DelegatedByHuman { .. }
        ));
    }

    #[test]
    fn policy_denied_without_delegation() {
        let result = evaluate_policy("agent-1", "agent-2", None);
        assert!(matches!(result, SendInternalPolicy::Denied { .. }));
    }

    #[test]
    fn rejects_external_recipient() {
        let draft = MailDraft {
            from: internal_addr("agent"),
            to: vec![MailAddress::new("user", "external.com")],
            cc: vec![],
            bcc: vec![],
            subject: "hi".to_string(),
            body_text: None,
            body_html: None,
            in_reply_to: None,
            references: vec![],
        };
        assert!(validate_internal_recipients(&draft).is_err());
    }

    #[test]
    fn accepts_all_internal_recipients() {
        let draft = MailDraft {
            from: internal_addr("agent"),
            to: vec![internal_addr("alice")],
            cc: vec![internal_addr("bob")],
            bcc: vec![],
            subject: "hi".to_string(),
            body_text: Some("hello".to_string()),
            body_html: None,
            in_reply_to: None,
            references: vec![],
        };
        assert!(validate_internal_recipients(&draft).is_ok());
    }
}
