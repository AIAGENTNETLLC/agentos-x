//! Mail capabilities for the AgentNet MAIL product — **market-descriptor + policy layer only**.
//!
//! # ARCHITECTURAL NOTICE — READ BEFORE MODIFYING
//!
//! This crate (`agent-capability`) is the **capability market display and policy declaration**
//! layer for mail capabilities.  It MUST NOT execute any real mail I/O.
//!
//! **Execution is structurally delegated to the AgentNet MAIL API product:**
//! - Send:      `POST /mail/v1/send`   (产品线/MAIL)
//! - Read/IMAP: MAIL worker (产品线/MAIL/mail-worker)
//!
//! Handlers for send capabilities (`mail.send.internal`, `mail.send.external`) always return
//! [`MailSendDelegatedToProduct`] — a typed error that signals "policy passed; forward to MAIL API".
//! This error is **never** a success value.  Callers must route to `POST /mail/v1/send` themselves.
//!
//! Handlers for read/search/subscribe capabilities return **descriptor-only receipts** — audit
//! metadata structures that describe the capability and policy decision.  They do NOT perform real
//! IMAP fetches; IMAP execution lives exclusively in the MAIL product.
//!
//! Adding real SMTP/IMAP imports or execution logic to this crate is a structural violation.
//! The `infra-mail` crate is intentionally NOT a dependency of `agent-capability`.
//!
//! # Seven capabilities
//!
//! | Capability ID             | Module              | Default policy                        |
//! |---------------------------|---------------------|---------------------------------------|
//! | `mail.send.internal`      | [`send_internal`]   | ALLOW if agent owns the from-mailbox  |
//! | `mail.send.external`      | [`send_external`]   | DENY — requires human grant           |
//! | `mail.read.self`          | [`read_self`]       | ALLOW if agent owns the mailbox       |
//! | `mail.read.shared`        | [`read_shared`]     | DENY — requires admin grant           |
//! | `mail.search.self`        | [`search_self`]     | ALLOW if agent owns the mailbox       |
//! | `mail.search.shared`      | [`search_shared`]   | DENY — requires admin grant           |
//! | `mail.subscribe.events`   | [`subscribe_events`]| ALLOW for owned; DENY for shared      |
//!
//! # Policy and receipt design
//!
//! Each module owns:
//! - An `*Input` / `*Output` pair (Serde-serialisable DTOs).
//! - An `evaluate_policy(...)` function that enforces the default grant/deny decision.
//! - A `build_receipt(...)` function that returns a [`kernel_mail_contracts::MailCapabilityReceipt`]
//!   stamped with the correct [`kernel_mail_contracts::MailCapabilityId`], recipient list, and a
//!   SHA-256 hash where applicable.
//!
//! M2 receipts carry optional principal-authorize metadata and use a non-placeholder digest
//! envelope. Product services fill the authorize fields when executing against the real PG
//! authorization gate.
//!
//! # Registry integration
//!
//! [`MailCapabilities::register`] inserts all 7 capabilities into the crate's [`crate::ToolRegistry`]
//! as `ToolDefinition` entries with appropriate `permissions`.  The registered `ToolHandler`
//! interprets `serde_json::Value` params as the relevant `*Input` type and runs the policy check.
//! Send capability handlers always return `Err(MailSendDelegatedToProduct::to_handler_err())`
//! — never `Ok(...)`.  Callers must forward the request to AgentNet MAIL API.

pub mod read_self;
pub mod read_shared;
pub mod search_self;
pub mod search_shared;
pub mod send_external;
pub mod send_internal;
pub mod subscribe_events;

use crate::{
    ParameterDefinition, ParameterType, Permission, PermissionType, ToolDefinition, ToolRegistry,
};
use kernel_mail_contracts::MailCapabilityId;
use std::sync::Arc;

/// Hard seal: returned by every send-capability handler when policy passes.
///
/// This is **not** a success — it means "policy approved; you MUST forward to AgentNet MAIL API".
/// The shared `agent-capability` crate structurally cannot execute mail sends (no `infra-mail`
/// dependency).  Any code that receives `Ok(...)` from a send handler has a bug.
///
/// # How to use
///
/// ```ignore
/// // In a MAIL product route handler — after calling the capability registry:
/// match registry.execute(&req) {
///     result if result.error.as_deref() == Some(MailSendDelegatedToProduct::SENTINEL) => {
///         // Policy passed — forward the draft to POST /mail/v1/send
///     }
///     result if !result.success => { /* policy denied */ }
///     _ => unreachable!("send handlers never return Ok"),
/// }
/// ```
#[must_use = "MailSendDelegatedToProduct signals that execution must be forwarded to AgentNet MAIL API POST /mail/v1/send — do not discard"]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailSendDelegatedToProduct {
    /// The MAIL API endpoint that should execute this send.
    pub api_endpoint: &'static str,
}

impl MailSendDelegatedToProduct {
    /// Machine-readable sentinel embedded in the handler `Err(String)`.
    /// Callers can match on this to distinguish "policy passed, forward to MAIL API" from
    /// "policy denied" errors.
    pub const SENTINEL: &'static str = "EXECUTION_DELEGATED_TO_MAIL_PRODUCT:POST:/mail/v1/send";

    /// Construct the delegation signal for the default send endpoint.
    #[cold]
    #[inline(never)]
    pub fn for_send() -> Self {
        Self {
            api_endpoint: "/mail/v1/send",
        }
    }

    /// Convert to the `Err(String)` form expected by [`crate::ToolHandler`].
    ///
    /// The returned string begins with [`Self::SENTINEL`] so callers can detect it reliably.
    #[cold]
    #[inline(never)]
    pub fn to_handler_err(&self) -> String {
        format!(
            "{} — real execution belongs to AgentNet MAIL API (产品线/MAIL); \
             this shared crate is market-descriptor + policy only",
            Self::SENTINEL
        )
    }
}

/// Bundles all 7 mail capabilities and provides a single registration entry point.
pub struct MailCapabilities;

impl MailCapabilities {
    /// Register all 7 mail capabilities into `registry`.
    ///
    /// Each capability is registered as a [`crate::ToolDefinition`] whose tool_id matches
    /// [`MailCapabilityId::as_str()`].  The handlers enforce the default policy and then either
    /// return contract DTOs for read/search/subscribe previews or descriptive error strings for
    /// send capabilities whose execution is owned by AgentNet MAIL API.
    pub fn register(registry: &mut ToolRegistry) {
        register_send_internal(registry);
        register_send_external(registry);
        register_read_self(registry);
        register_read_shared(registry);
        register_search_self(registry);
        register_search_shared(registry);
        register_subscribe_events(registry);
    }

    /// Return the canonical tool_id strings for all 7 mail capabilities.
    pub fn capability_ids() -> [&'static str; 7] {
        [
            MailCapabilityId::SendInternal.as_str(),
            MailCapabilityId::SendExternal.as_str(),
            MailCapabilityId::ReadSelf.as_str(),
            MailCapabilityId::ReadShared.as_str(),
            MailCapabilityId::SearchSelf.as_str(),
            MailCapabilityId::SearchShared.as_str(),
            MailCapabilityId::SubscribeEvents.as_str(),
        ]
    }
}

// ---- registration helpers -----------------------------------------------------------------------

fn register_send_internal(registry: &mut ToolRegistry) {
    let id = MailCapabilityId::SendInternal.as_str();
    registry.register_tool(
        ToolDefinition {
            tool_id: id.to_string(),
            name: "Send Internal Mail".to_string(),
            description: "Send a mail message where all recipients are within the aiagentnet.cloud domain. \
                          Allowed by default when the agent owns the from-mailbox or holds a human delegation grant."
                .to_string(),
            parameters: vec![
                ParameterDefinition {
                    name: "from_mailbox".to_string(),
                    parameter_type: ParameterType::Object,
                    required: true,
                    description: "MailAddress of the sender mailbox (must be owned by the agent or delegated)".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "draft".to_string(),
                    parameter_type: ParameterType::Object,
                    required: true,
                    description: "MailDraft — to/cc/bcc must all be @aiagentnet.cloud".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "human_grant_id".to_string(),
                    parameter_type: ParameterType::String,
                    required: false,
                    description: "Human delegation grant ID (required when agent is not the mailbox owner)".to_string(),
                    default_value: None,
                },
            ],
            permissions: vec![Permission {
                permission_type: PermissionType::Execute,
                resource: "mail.send.internal".to_string(),
            }],
        },
        Arc::new(|params| {
            let input: send_internal::SendInternalInput =
                serde_json::from_value(params).map_err(|e| e.to_string())?;
            send_internal::validate_internal_recipients(&input.draft)?;
            // Policy evaluation: in the handler we default to requiring ownership.
            // `agent_principal_id` would come from the execution context in production;
            // here we treat `from_mailbox.local` as the principal for contract validation.
            let owner_principal = input.from_mailbox.local.clone();
            let policy = send_internal::evaluate_policy(
                &owner_principal,
                &owner_principal,
                input.human_grant_id.as_deref(),
            );
            match policy {
                send_internal::SendInternalPolicy::Denied { reason } => Err(reason),
                // Policy passed — execution is structurally delegated to AgentNet MAIL API.
                // This crate (agent-capability) has no infra-mail dependency and MUST NOT
                // perform real SMTP sends.  The caller must forward to POST /mail/v1/send.
                _ => Err(MailSendDelegatedToProduct::for_send().to_handler_err()),
            }
        }),
    );
}

fn register_send_external(registry: &mut ToolRegistry) {
    let id = MailCapabilityId::SendExternal.as_str();
    registry.register_tool(
        ToolDefinition {
            tool_id: id.to_string(),
            name: "Send External Mail".to_string(),
            description: "Send a mail message to any recipient domain. \
                          DENIED by default — requires an explicit human grant (human_grant_id)."
                .to_string(),
            parameters: vec![
                ParameterDefinition {
                    name: "from_mailbox".to_string(),
                    parameter_type: ParameterType::Object,
                    required: true,
                    description: "MailAddress of the sender mailbox".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "draft".to_string(),
                    parameter_type: ParameterType::Object,
                    required: true,
                    description: "MailDraft — recipients may be any domain".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "human_grant_id".to_string(),
                    parameter_type: ParameterType::String,
                    required: true,
                    description: "Explicit human grant authorizing external send — REQUIRED"
                        .to_string(),
                    default_value: None,
                },
            ],
            permissions: vec![Permission {
                permission_type: PermissionType::Execute,
                resource: "mail.send.external".to_string(),
            }],
        },
        Arc::new(|params| {
            let input: send_external::SendExternalInput =
                serde_json::from_value(params).map_err(|e| e.to_string())?;
            match send_external::evaluate_policy(input.human_grant_id.as_deref()) {
                send_external::SendExternalPolicyResult::Denied { reason } => Err(reason),
                // Policy passed — execution is structurally delegated to AgentNet MAIL API.
                // This crate (agent-capability) has no infra-mail dependency and MUST NOT
                // perform real SMTP sends.  The caller must forward to POST /mail/v1/send.
                send_external::SendExternalPolicyResult::Allowed { .. } => {
                    Err(MailSendDelegatedToProduct::for_send().to_handler_err())
                }
            }
        }),
    );
}

fn register_read_self(registry: &mut ToolRegistry) {
    let id = MailCapabilityId::ReadSelf.as_str();
    registry.register_tool(
        ToolDefinition {
            tool_id: id.to_string(),
            name: "Read Own Mail".to_string(),
            description: "Fetch a single mail message from a mailbox the agent owns.".to_string(),
            parameters: vec![
                ParameterDefinition {
                    name: "mailbox".to_string(),
                    parameter_type: ParameterType::Object,
                    required: true,
                    description: "MailAddress of the agent-owned mailbox".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "folder".to_string(),
                    parameter_type: ParameterType::Object,
                    required: true,
                    description: "MailFolder to fetch from".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "uid".to_string(),
                    parameter_type: ParameterType::Number,
                    required: true,
                    description: "IMAP UID of the message".to_string(),
                    default_value: None,
                },
            ],
            permissions: vec![Permission {
                permission_type: PermissionType::Read,
                resource: "mail.read.self".to_string(),
            }],
        },
        Arc::new(|params| {
            let input: read_self::ReadSelfInput =
                serde_json::from_value(params).map_err(|e| e.to_string())?;
            // Market-descriptor only: treat mailbox.local as the owner principal.
            // No real IMAP fetch occurs here — IMAP execution lives exclusively in
            // AgentNet MAIL product (产品线/MAIL/mail-worker).  This handler returns a
            // policy receipt (audit metadata) only; the caller is responsible for
            // forwarding to the MAIL API for real message retrieval.
            let owner = input.mailbox.local.clone();
            match read_self::evaluate_policy(&owner, &owner) {
                read_self::ReadSelfPolicy::Denied { reason } => Err(reason),
                read_self::ReadSelfPolicy::Allowed => {
                    let receipt = read_self::build_receipt(&owner, &input.mailbox, input.uid);
                    serde_json::to_value(&receipt).map_err(|e| e.to_string())
                }
            }
        }),
    );
}

fn register_read_shared(registry: &mut ToolRegistry) {
    let id = MailCapabilityId::ReadShared.as_str();
    registry.register_tool(
        ToolDefinition {
            tool_id: id.to_string(),
            name: "Read Shared Mailbox".to_string(),
            description: "Fetch a single message from a shared/team mailbox. \
                          DENIED by default — requires enterprise OS admin grant."
                .to_string(),
            parameters: vec![
                ParameterDefinition {
                    name: "mailbox".to_string(),
                    parameter_type: ParameterType::Object,
                    required: true,
                    description: "MailAddress of the shared mailbox".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "folder".to_string(),
                    parameter_type: ParameterType::Object,
                    required: true,
                    description: "MailFolder to fetch from".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "uid".to_string(),
                    parameter_type: ParameterType::Number,
                    required: true,
                    description: "IMAP UID of the message".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "admin_grant_id".to_string(),
                    parameter_type: ParameterType::String,
                    required: true,
                    description:
                        "Enterprise OS admin grant authorizing access to this shared mailbox"
                            .to_string(),
                    default_value: None,
                },
            ],
            permissions: vec![Permission {
                permission_type: PermissionType::Read,
                resource: "mail.read.shared".to_string(),
            }],
        },
        Arc::new(|params| {
            let input: read_shared::ReadSharedInput =
                serde_json::from_value(params).map_err(|e| e.to_string())?;
            match read_shared::evaluate_policy(input.admin_grant_id.as_deref()) {
                read_shared::ReadSharedPolicy::Denied { reason } => Err(reason),
                read_shared::ReadSharedPolicy::Allowed { grant_id } => {
                    let owner = input.mailbox.local.clone();
                    let receipt =
                        read_shared::build_receipt(&owner, &input.mailbox, input.uid, grant_id);
                    serde_json::to_value(&receipt).map_err(|e| e.to_string())
                }
            }
        }),
    );
}

fn register_search_self(registry: &mut ToolRegistry) {
    let id = MailCapabilityId::SearchSelf.as_str();
    registry.register_tool(
        ToolDefinition {
            tool_id: id.to_string(),
            name: "Search Own Mailbox".to_string(),
            description: "Search messages in a mailbox the agent owns.".to_string(),
            parameters: vec![
                ParameterDefinition {
                    name: "mailbox".to_string(),
                    parameter_type: ParameterType::Object,
                    required: true,
                    description: "MailAddress of the agent-owned mailbox".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "folder".to_string(),
                    parameter_type: ParameterType::Object,
                    required: true,
                    description: "MailFolder to search in".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "query".to_string(),
                    parameter_type: ParameterType::String,
                    required: true,
                    description: "Search query (keyword, IMAP SEARCH criteria, etc.)".to_string(),
                    default_value: None,
                },
            ],
            permissions: vec![Permission {
                permission_type: PermissionType::Read,
                resource: "mail.search.self".to_string(),
            }],
        },
        Arc::new(|params| {
            let input: search_self::SearchSelfInput =
                serde_json::from_value(params).map_err(|e| e.to_string())?;
            let owner = input.mailbox.local.clone();
            match search_self::evaluate_policy(&owner, &owner) {
                search_self::SearchSelfPolicy::Denied { reason } => Err(reason),
                search_self::SearchSelfPolicy::Allowed => {
                    let receipt = search_self::build_receipt(&owner, &input.mailbox, &input.query);
                    serde_json::to_value(&receipt).map_err(|e| e.to_string())
                }
            }
        }),
    );
}

fn register_search_shared(registry: &mut ToolRegistry) {
    let id = MailCapabilityId::SearchShared.as_str();
    registry.register_tool(
        ToolDefinition {
            tool_id: id.to_string(),
            name: "Search Shared Mailbox".to_string(),
            description: "Search messages in a shared/team mailbox. \
                          DENIED by default — requires enterprise OS admin grant."
                .to_string(),
            parameters: vec![
                ParameterDefinition {
                    name: "mailbox".to_string(),
                    parameter_type: ParameterType::Object,
                    required: true,
                    description: "MailAddress of the shared mailbox".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "folder".to_string(),
                    parameter_type: ParameterType::Object,
                    required: true,
                    description: "MailFolder to search in".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "query".to_string(),
                    parameter_type: ParameterType::String,
                    required: true,
                    description: "Search query".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "admin_grant_id".to_string(),
                    parameter_type: ParameterType::String,
                    required: true,
                    description:
                        "Enterprise OS admin grant authorizing search on this shared mailbox"
                            .to_string(),
                    default_value: None,
                },
            ],
            permissions: vec![Permission {
                permission_type: PermissionType::Read,
                resource: "mail.search.shared".to_string(),
            }],
        },
        Arc::new(|params| {
            let input: search_shared::SearchSharedInput =
                serde_json::from_value(params).map_err(|e| e.to_string())?;
            match search_shared::evaluate_policy(input.admin_grant_id.as_deref()) {
                search_shared::SearchSharedPolicy::Denied { reason } => Err(reason),
                search_shared::SearchSharedPolicy::Allowed { grant_id } => {
                    let owner = input.mailbox.local.clone();
                    let receipt = search_shared::build_receipt(
                        &owner,
                        &input.mailbox,
                        &input.query,
                        grant_id,
                    );
                    serde_json::to_value(&receipt).map_err(|e| e.to_string())
                }
            }
        }),
    );
}

fn register_subscribe_events(registry: &mut ToolRegistry) {
    let id = MailCapabilityId::SubscribeEvents.as_str();
    registry.register_tool(
        ToolDefinition {
            tool_id: id.to_string(),
            name: "Subscribe to Mail Events".to_string(),
            description: "Subscribe to real-time mail events for a mailbox the agent can read. \
                          Returns a subscription_id; the agent runtime sets up the event channel."
                .to_string(),
            parameters: vec![
                ParameterDefinition {
                    name: "mailbox".to_string(),
                    parameter_type: ParameterType::Object,
                    required: true,
                    description: "MailAddress to subscribe to".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "event_filter".to_string(),
                    parameter_type: ParameterType::Array,
                    required: false,
                    description: "Optional list of event type strings to filter (e.g. MessageReceived). Omit for all events.".to_string(),
                    default_value: None,
                },
                ParameterDefinition {
                    name: "admin_grant_id".to_string(),
                    parameter_type: ParameterType::String,
                    required: false,
                    description: "Admin grant for shared mailbox subscriptions".to_string(),
                    default_value: None,
                },
            ],
            permissions: vec![Permission {
                permission_type: PermissionType::Read,
                resource: "mail.subscribe.events".to_string(),
            }],
        },
        Arc::new(|params| {
            let input: subscribe_events::SubscribeEventsInput =
                serde_json::from_value(params).map_err(|e| e.to_string())?;
            let owner = input.mailbox.local.clone();
            let policy = subscribe_events::evaluate_policy(
                &owner,
                &owner,
                input.admin_grant_id.as_deref(),
            );
            match policy {
                subscribe_events::SubscribeEventsPolicy::Denied { reason } => Err(reason),
                allowed => {
                    let grant_id = match &allowed {
                        subscribe_events::SubscribeEventsPolicy::AllowedShared { grant_id } => {
                            Some(grant_id.clone())
                        }
                        _ => None,
                    };
                    let sub_id =
                        subscribe_events::make_subscription_id(&owner, &input.mailbox);
                    let receipt = subscribe_events::build_receipt(
                        &owner,
                        &input.mailbox,
                        &sub_id,
                        grant_id,
                    );
                    let active_filters = input.event_filter.unwrap_or_default();
                    let output = subscribe_events::SubscribeEventsOutput {
                        receipt,
                        subscription_id: sub_id,
                        active_filters,
                    };
                    serde_json::to_value(&output).map_err(|e| e.to_string())
                }
            }
        }),
    );
}

// ---- seal tests ---------------------------------------------------------------------------------

#[cfg(test)]
mod seal_tests {
    use super::*;
    use kernel_mail_contracts::MailAddress;

    /// Build a minimal registry with only the send capabilities registered.
    fn send_registry() -> ToolRegistry {
        let mut r = ToolRegistry::new();
        register_send_internal(&mut r);
        register_send_external(&mut r);
        r
    }

    /// Helper: execute a tool and return the raw error string, asserting it is an Err.
    fn exec_err(registry: &ToolRegistry, tool_id: &str, params: serde_json::Value) -> String {
        use crate::ToolExecutionRequest;
        let result = registry.execute(&ToolExecutionRequest {
            tool_id: tool_id.to_string(),
            params,
            user_id: None,
        });
        assert!(
            !result.success,
            "send handler must never succeed in the shared agent-capability crate"
        );
        result.error.expect("error string must be present")
    }

    /// SEAL TEST: `mail.send.internal` — policy-allowed path must return the delegation sentinel,
    /// never `Ok(...)`.  This is the regression guard ensuring shared crate never executes sends.
    #[test]
    fn send_internal_policy_allowed_returns_delegation_sentinel() {
        let registry = send_registry();
        let addr = MailAddress::new("agent-bot", "aiagentnet.cloud");
        let params = serde_json::json!({
            "from_mailbox": {"local": "agent-bot", "domain": "aiagentnet.cloud"},
            "draft": {
                "from": {"local": "agent-bot", "domain": "aiagentnet.cloud"},
                "to": [{"local": "alice", "domain": "aiagentnet.cloud"}],
                "cc": [],
                "bcc": [],
                "subject": "hello",
                "body_text": null,
                "body_html": null,
                "in_reply_to": null,
                "references": []
            }
        });
        let _ = addr; // suppress unused warning
        let err = exec_err(&registry, MailCapabilityId::SendInternal.as_str(), params);
        assert!(
            err.contains(MailSendDelegatedToProduct::SENTINEL),
            "expected delegation sentinel in error, got: {err:?}"
        );
    }

    /// SEAL TEST: `mail.send.external` — policy-allowed path (with grant) must return the
    /// delegation sentinel, never `Ok(...)`.
    #[test]
    fn send_external_policy_allowed_returns_delegation_sentinel() {
        let registry = send_registry();
        let params = serde_json::json!({
            "from_mailbox": {"local": "agent-bot", "domain": "aiagentnet.cloud"},
            "draft": {
                "from": {"local": "agent-bot", "domain": "aiagentnet.cloud"},
                "to": [{"local": "partner", "domain": "external.com"}],
                "cc": [],
                "bcc": [],
                "subject": "hi partner",
                "body_text": null,
                "body_html": null,
                "in_reply_to": null,
                "references": []
            },
            "human_grant_id": "grant-abc-123"
        });
        let err = exec_err(&registry, MailCapabilityId::SendExternal.as_str(), params);
        assert!(
            err.contains(MailSendDelegatedToProduct::SENTINEL),
            "expected delegation sentinel in error, got: {err:?}"
        );
    }

    /// SEAL TEST: `MailSendDelegatedToProduct::for_send()` is the single construction point.
    /// Verify sentinel is stable and the typed struct is not accidentally `Ok`-able.
    #[test]
    fn delegation_sentinel_is_stable_and_well_formed() {
        let delegation = MailSendDelegatedToProduct::for_send();
        assert_eq!(delegation.api_endpoint, "/mail/v1/send");
        let err_str = delegation.to_handler_err();
        assert!(err_str.starts_with(MailSendDelegatedToProduct::SENTINEL));
        assert!(err_str.contains("AgentNet MAIL API"));
    }
}
