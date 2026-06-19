//! Cross-product shared mail DTO, event, error, and capability contract crate for Yu Mail (M1).
//!
//! Consumed by: `im-service`, `control-plane`, `agent-capability`, `agent-runtime`.
//!
//! Enable the `schema` feature to derive `schemars::JsonSchema` on all public types.

pub mod account;
pub mod address;
pub mod binding;
pub mod capability;
pub mod draft;
pub mod error;
pub mod events;
pub mod message;

pub use account::{
    MailAccountGrant, MailAccountProvisioningStatus, MailAccountRequest, MailAccountRequestStatus,
    MailQuota,
};
pub use address::{MailAddress, MailAddressParseError};
pub use binding::MailboxCredentialBinding;
pub use capability::{MailCapabilityId, MailCapabilityReceipt};
pub use draft::{MailDraft, SentReceipt};
pub use error::MailError;
pub use events::MailEvent;
pub use message::{MailAttachment, MailFlags, MailFolder, MailMessage, MailMessageSummary};

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    // ---- MailAddress ----

    #[test]
    fn mail_address_parse_bare() {
        let addr: MailAddress = "user@example.com".parse().unwrap();
        assert_eq!(addr.local, "user");
        assert_eq!(addr.domain, "example.com");
        assert_eq!(addr.display_name, None);
        assert_eq!(addr.to_string(), "user@example.com");
    }

    #[test]
    fn mail_address_parse_with_display_name() {
        let addr: MailAddress = "Display Name <user@example.com>".parse().unwrap();
        assert_eq!(addr.local, "user");
        assert_eq!(addr.domain, "example.com");
        assert_eq!(addr.display_name.as_deref(), Some("Display Name"));
        assert_eq!(addr.to_string(), "Display Name <user@example.com>");
    }

    #[test]
    fn mail_address_parse_angle_no_display() {
        let addr: MailAddress = "<user@example.com>".parse().unwrap();
        assert_eq!(addr.local, "user");
        assert_eq!(addr.display_name, None);
    }

    #[test]
    fn mail_address_parse_invalid() {
        assert!("notanaddress".parse::<MailAddress>().is_err());
        assert!("@nodomain".parse::<MailAddress>().is_err());
    }

    // ---- MailCapabilityId str round-trip ----

    #[test]
    fn capability_id_round_trip() {
        let ids = [
            MailCapabilityId::SendInternal,
            MailCapabilityId::SendExternal,
            MailCapabilityId::ReadSelf,
            MailCapabilityId::ReadShared,
            MailCapabilityId::SearchSelf,
            MailCapabilityId::SearchShared,
            MailCapabilityId::SubscribeEvents,
        ];
        for id in &ids {
            let s = id.as_str();
            let back = MailCapabilityId::from_capability_str(s).expect("round-trip failed");
            assert_eq!(id, &back);
        }
    }

    // ---- Serde round-trips ----

    fn sample_address() -> MailAddress {
        MailAddress::with_display_name("Test User", "example.com", "Test User")
    }

    #[test]
    fn mail_message_serde_round_trip() {
        let msg = MailMessage {
            summary: MailMessageSummary {
                uid: 1,
                folder: "INBOX".to_string(),
                from: sample_address(),
                to: vec![sample_address()],
                subject: "Hello".to_string(),
                snippet: "Hi there".to_string(),
                received_at: Utc::now(),
                flags: MailFlags::default(),
                size_bytes: 1024,
            },
            headers: serde_json::json!({"X-Custom": "value"}),
            body_text: Some("Hello world".to_string()),
            body_html: None,
            attachments: vec![],
        };
        let json = serde_json::to_string(&msg).unwrap();
        let back: MailMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(back.summary.uid, 1);
        assert_eq!(back.summary.subject, "Hello");
    }

    #[test]
    fn mail_draft_serde_round_trip() {
        let draft = MailDraft {
            from: sample_address(),
            to: vec![sample_address()],
            cc: vec![],
            bcc: vec![],
            subject: "Re: test".to_string(),
            body_text: Some("body".to_string()),
            body_html: None,
            in_reply_to: Some("<abc@example.com>".to_string()),
            references: vec!["<abc@example.com>".to_string()],
        };
        let json = serde_json::to_string(&draft).unwrap();
        let back: MailDraft = serde_json::from_str(&json).unwrap();
        assert_eq!(back.subject, "Re: test");
    }

    #[test]
    fn mail_account_request_serde_round_trip() {
        let req = MailAccountRequest {
            id: "req-1".to_string(),
            requester_principal_id: "usr-1".to_string(),
            requested_local_part: "alice".to_string(),
            requested_domain: "corp.example.com".to_string(),
            purpose: "agent mail".to_string(),
            status: MailAccountRequestStatus::Pending,
            approver_principal_id: None,
            approved_at: None,
            rejection_reason: None,
            provisioning_status: MailAccountProvisioningStatus::NotStarted,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let json = serde_json::to_string(&req).unwrap();
        let back: MailAccountRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back.id, "req-1");
        assert_eq!(back.status, MailAccountRequestStatus::Pending);
    }

    #[test]
    fn mail_event_message_received_serde_round_trip() {
        let event = MailEvent::MessageReceived {
            mailbox_owner_principal_id: "usr-1".to_string(),
            uid: 42,
            from: sample_address(),
            subject: "Ping".to_string(),
            snippet: "ping".to_string(),
            received_at: Utc::now(),
        };
        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains("\"type\":\"message_received\""));
        let back: MailEvent = serde_json::from_str(&json).unwrap();
        matches!(back, MailEvent::MessageReceived { uid: 42, .. });
    }

    #[test]
    fn mail_event_account_provisioned_serde_round_trip() {
        let event = MailEvent::AccountProvisioned {
            request_id: "req-1".to_string(),
            mailbox_address: sample_address(),
            temporary_password_secret_ref: "secret/mail/alice".to_string(),
        };
        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains("\"type\":\"account_provisioned\""));
        let _back: MailEvent = serde_json::from_str(&json).unwrap();
    }

    // ---- JsonSchema generation (only compiled with schema feature) ----

    #[cfg(feature = "schema")]
    #[test]
    fn schema_generation_does_not_panic() {
        use schemars::schema_for;
        let _ = schema_for!(MailMessage);
        let _ = schema_for!(MailDraft);
        let _ = schema_for!(MailAccountRequest);
        let _ = schema_for!(MailEvent);
        let _ = schema_for!(MailCapabilityId);
        let _ = schema_for!(MailCapabilityReceipt);
        let _ = schema_for!(MailboxCredentialBinding);
        let _ = schema_for!(MailQuota);
    }
}
