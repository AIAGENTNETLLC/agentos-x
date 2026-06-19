//! Integration tests for the 7 Yu Mail M1 capabilities.
//!
//! Tests:
//! 1. All 7 capabilities register successfully by ID.
//! 2. `mail.send.internal` publishes a contract but refuses direct relay execution.
//! 3. `mail.send.external` is DENIED without a grant.
//! 4. `mail.send.external` validates grants but refuses direct relay execution.

use agent_capability::{
    mail::MailCapabilities, Permission, PermissionType, ToolExecutionRequest, ToolRegistry,
};
use kernel_mail_contracts::{MailAddress, MailCapabilityId, MailDraft};

fn make_registry() -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    MailCapabilities::register(&mut registry);
    registry
}

fn internal_addr(local: &str) -> MailAddress {
    MailAddress::new(local, "aiagentnet.cloud")
}

// ---------------------------------------------------------------------------
// 1. All 7 capabilities register by ID
// ---------------------------------------------------------------------------

#[test]
fn all_seven_capabilities_registered() {
    let registry = make_registry();
    for cap_id in MailCapabilities::capability_ids() {
        assert!(
            registry.has_tool(cap_id),
            "capability '{}' should be registered",
            cap_id
        );
    }
}

#[test]
fn capability_ids_match_mail_capability_id_strings() {
    let ids = MailCapabilities::capability_ids();
    assert_eq!(ids.len(), 7);
    assert!(ids.contains(&MailCapabilityId::SendInternal.as_str()));
    assert!(ids.contains(&MailCapabilityId::SendExternal.as_str()));
    assert!(ids.contains(&MailCapabilityId::ReadSelf.as_str()));
    assert!(ids.contains(&MailCapabilityId::ReadShared.as_str()));
    assert!(ids.contains(&MailCapabilityId::SearchSelf.as_str()));
    assert!(ids.contains(&MailCapabilityId::SearchShared.as_str()));
    assert!(ids.contains(&MailCapabilityId::SubscribeEvents.as_str()));
}

// ---------------------------------------------------------------------------
// 2. mail.send.internal — published contract, execution owned by MAIL API
// ---------------------------------------------------------------------------

#[test]
fn send_internal_refuses_direct_relay_execution() {
    let mut registry = make_registry();

    // Grant permission to the "agent-1" user
    let granted = registry.authorize(
        MailCapabilityId::SendInternal.as_str(),
        "agent-1",
        vec![Permission {
            permission_type: PermissionType::Execute,
            resource: "mail.send.internal".to_string(),
        }],
    );
    assert!(granted, "authorization should succeed");

    let from = internal_addr("agent");
    let draft = MailDraft {
        from: from.clone(),
        to: vec![internal_addr("alice")],
        cc: vec![internal_addr("bob")],
        bcc: vec![],
        subject: "Hello internal".to_string(),
        body_text: Some("body text here".to_string()),
        body_html: None,
        in_reply_to: None,
        references: vec![],
    };

    let params = serde_json::json!({
        "from_mailbox": from,
        "draft": draft,
        "human_grant_id": null
    });

    let result = registry.execute(&ToolExecutionRequest {
        tool_id: MailCapabilityId::SendInternal.as_str().to_string(),
        params,
        user_id: Some("agent-1".to_string()),
    });

    assert!(
        !result.success,
        "shared capability registry must not perform mail relay execution"
    );
    let error = result.error.expect("error message should be present");
    assert!(error.contains("AgentNet MAIL API"), "got: {}", error);
    assert!(!error.contains("stub"), "got: {}", error);
}

// ---------------------------------------------------------------------------
// 3. mail.send.external — DENIED without grant
// ---------------------------------------------------------------------------

#[test]
fn send_external_denied_without_grant() {
    let mut registry = make_registry();

    // Grant permission so the ToolRegistry permission layer doesn't block us
    registry.authorize(
        MailCapabilityId::SendExternal.as_str(),
        "agent-1",
        vec![Permission {
            permission_type: PermissionType::Execute,
            resource: "mail.send.external".to_string(),
        }],
    );

    let from = internal_addr("agent");
    let draft = MailDraft {
        from: from.clone(),
        to: vec![MailAddress::new("external_user", "gmail.com")],
        cc: vec![],
        bcc: vec![],
        subject: "External mail".to_string(),
        body_text: Some("body".to_string()),
        body_html: None,
        in_reply_to: None,
        references: vec![],
    };

    // No human_grant_id → should be denied by capability policy
    let params = serde_json::json!({
        "from_mailbox": from,
        "draft": draft,
        "human_grant_id": null
    });

    let result = registry.execute(&ToolExecutionRequest {
        tool_id: MailCapabilityId::SendExternal.as_str().to_string(),
        params,
        user_id: Some("agent-1".to_string()),
    });

    assert!(
        !result.success,
        "send_external without grant should be denied"
    );
    let error = result.error.expect("error message should be present");
    assert!(
        error.contains("human_grant_id") || error.contains("DENY") || error.contains("grant"),
        "error should mention grant requirement; got: {}",
        error
    );
}

// ---------------------------------------------------------------------------
// 4. mail.send.external — grant validation, execution owned by MAIL API
// ---------------------------------------------------------------------------

#[test]
fn send_external_with_grant_refuses_direct_relay_execution() {
    let mut registry = make_registry();

    registry.authorize(
        MailCapabilityId::SendExternal.as_str(),
        "agent-1",
        vec![Permission {
            permission_type: PermissionType::Execute,
            resource: "mail.send.external".to_string(),
        }],
    );

    let from = internal_addr("agent");
    let draft = MailDraft {
        from: from.clone(),
        to: vec![MailAddress::new("partner", "external-corp.com")],
        cc: vec![],
        bcc: vec![],
        subject: "External mail with grant".to_string(),
        body_text: Some("body".to_string()),
        body_html: None,
        in_reply_to: None,
        references: vec![],
    };

    let params = serde_json::json!({
        "from_mailbox": from,
        "draft": draft,
        "human_grant_id": "grant-human-42"
    });

    let result = registry.execute(&ToolExecutionRequest {
        tool_id: MailCapabilityId::SendExternal.as_str().to_string(),
        params,
        user_id: Some("agent-1".to_string()),
    });

    assert!(
        !result.success,
        "shared capability registry must not perform external mail relay execution"
    );
    let error = result.error.expect("error message should be present");
    assert!(error.contains("AgentNet MAIL API"), "got: {}", error);
    assert!(!error.contains("stub"), "got: {}", error);
}

// ---------------------------------------------------------------------------
// 5. mail.read.shared — DENIED without admin grant
// ---------------------------------------------------------------------------

#[test]
fn read_shared_denied_without_grant() {
    let mut registry = make_registry();

    registry.authorize(
        MailCapabilityId::ReadShared.as_str(),
        "agent-1",
        vec![Permission {
            permission_type: PermissionType::Read,
            resource: "mail.read.shared".to_string(),
        }],
    );

    let params = serde_json::json!({
        "mailbox": MailAddress::new("shared-inbox", "aiagentnet.cloud"),
        "folder": { "type": "inbox" },
        "uid": 42,
        "admin_grant_id": null
    });

    let result = registry.execute(&ToolExecutionRequest {
        tool_id: MailCapabilityId::ReadShared.as_str().to_string(),
        params,
        user_id: Some("agent-1".to_string()),
    });

    assert!(
        !result.success,
        "read_shared without grant should be denied"
    );
}

// ---------------------------------------------------------------------------
// 6. mail.subscribe.events — subscription_id is returned for owned mailbox
// ---------------------------------------------------------------------------

#[test]
fn subscribe_events_returns_subscription_id_for_owned_mailbox() {
    let mut registry = make_registry();

    registry.authorize(
        MailCapabilityId::SubscribeEvents.as_str(),
        "agent-1",
        vec![Permission {
            permission_type: PermissionType::Read,
            resource: "mail.subscribe.events".to_string(),
        }],
    );

    let mailbox = internal_addr("agent");
    let params = serde_json::json!({
        "mailbox": mailbox,
        "event_filter": ["MessageReceived", "MessageSeen"],
        "admin_grant_id": null
    });

    let result = registry.execute(&ToolExecutionRequest {
        tool_id: MailCapabilityId::SubscribeEvents.as_str().to_string(),
        params,
        user_id: Some("agent-1".to_string()),
    });

    assert!(
        result.success,
        "subscribe_events for owned mailbox should succeed: {:?}",
        result.error
    );
    let data = result.data.unwrap();
    let sub_id = data["subscription_id"].as_str().unwrap();
    assert!(
        sub_id.starts_with("sub_"),
        "subscription_id should start with sub_; got {}",
        sub_id
    );
    let filters = data["active_filters"].as_array().unwrap();
    assert_eq!(filters.len(), 2);
}
