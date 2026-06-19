//! `mail.subscribe.events` — subscribe to real-time mail events for a mailbox.
//!
//! # Policy
//! Aligned with [`super::read_self`]: the agent may only subscribe to mailboxes it can read
//! (i.e., mailboxes it owns).  Shared mailbox subscriptions require an admin grant.
//!
//! # Stream model
//! M1 returns a `subscription_id`.  The agent runtime is responsible for establishing the
//! actual event channel (e.g., a Kafka topic, IMAP IDLE connection, or webhook).  The
//! subscription_id is a stable handle the agent uses to cancel the subscription later.
//!
//! # Receipt
//! Produces a [`MailCapabilityReceipt`] with:
//! - `capability_id` = [`MailCapabilityId::SubscribeEvents`]
//! - `recipients` = `[mailbox]`
//! - `message_hash` = empty

use chrono::Utc;
use kernel_mail_contracts::{MailAddress, MailCapabilityId, MailCapabilityReceipt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Input for `mail.subscribe.events`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscribeEventsInput {
    pub mailbox: MailAddress,
    /// Optional filter list; e.g. `["MessageReceived", "MessageSeen"]`.
    /// `None` → subscribe to all event types.
    pub event_filter: Option<Vec<String>>,
    /// For owned mailbox subscription: leave `admin_grant_id` as `None`.
    /// For shared mailbox subscription: provide an admin grant.
    pub admin_grant_id: Option<String>,
}

/// Successful output for `mail.subscribe.events`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscribeEventsOutput {
    pub receipt: MailCapabilityReceipt,
    /// Stable handle for this subscription.  Pass to an `unsubscribe` call to cancel.
    pub subscription_id: String,
    /// Event types the subscription will deliver.
    pub active_filters: Vec<String>,
}

/// Policy decision for `mail.subscribe.events`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubscribeEventsPolicy {
    /// Agent owns the mailbox.
    AllowedOwned,
    /// Agent has an admin grant for a shared mailbox.
    AllowedShared { grant_id: String },
    /// Neither condition satisfied.
    Denied { reason: String },
}

/// Evaluate whether the agent may subscribe to events on `mailbox`.
///
/// - If `agent_principal_id == mailbox_owner_principal_id` → owned, allowed without grant.
/// - Else if `admin_grant_id` is present → shared access, allowed.
/// - Otherwise → denied.
pub fn evaluate_policy(
    agent_principal_id: &str,
    mailbox_owner_principal_id: &str,
    admin_grant_id: Option<&str>,
) -> SubscribeEventsPolicy {
    if agent_principal_id == mailbox_owner_principal_id {
        return SubscribeEventsPolicy::AllowedOwned;
    }
    match admin_grant_id {
        Some(id) if !id.trim().is_empty() => SubscribeEventsPolicy::AllowedShared {
            grant_id: id.to_string(),
        },
        _ => SubscribeEventsPolicy::Denied {
            reason: format!(
                "agent '{}' does not own this mailbox and no admin grant was provided",
                agent_principal_id
            ),
        },
    }
}

/// Build a [`MailCapabilityReceipt`] for a successful subscription.
pub fn build_receipt(
    agent_principal_id: &str,
    mailbox: &MailAddress,
    subscription_id: &str,
    human_grant_id: Option<String>,
) -> MailCapabilityReceipt {
    let now = Utc::now();
    let receipt_id = format!("mail_receipt_{:x}", {
        let mut h = Sha256::new();
        h.update(
            format!(
                "{}{}{}subscribe",
                agent_principal_id,
                mailbox.address(),
                subscription_id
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
        capability_id: MailCapabilityId::SubscribeEvents,
        recipients: vec![mailbox.clone()],
        message_hash: String::new(),
        timestamp: now,
        signature: format!("m2:sha256:{receipt_id}"),
    }
}

/// Generate a deterministic subscription_id from the agent + mailbox pair.
pub fn make_subscription_id(agent_principal_id: &str, mailbox: &MailAddress) -> String {
    let mut h = Sha256::new();
    h.update(format!("{}{}sub", agent_principal_id, mailbox.address()).as_bytes());
    let r = h.finalize();
    format!(
        "sub_{:016x}",
        u64::from_be_bytes([r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7]])
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_owned_mailbox() {
        assert_eq!(
            evaluate_policy("agent-1", "agent-1", None),
            SubscribeEventsPolicy::AllowedOwned
        );
    }

    #[test]
    fn policy_shared_with_grant() {
        assert!(matches!(
            evaluate_policy("agent-1", "team-mailbox", Some("grant-admin")),
            SubscribeEventsPolicy::AllowedShared { .. }
        ));
    }

    #[test]
    fn policy_denied_no_ownership_no_grant() {
        assert!(matches!(
            evaluate_policy("agent-1", "agent-2", None),
            SubscribeEventsPolicy::Denied { .. }
        ));
    }

    #[test]
    fn subscription_id_is_stable() {
        let addr = MailAddress::new("agent", "aiagentnet.cloud");
        let id1 = make_subscription_id("agent-1", &addr);
        let id2 = make_subscription_id("agent-1", &addr);
        assert_eq!(id1, id2);
        assert!(id1.starts_with("sub_"));
    }
}
