//! AGPK — Agent Package lifecycle facade (pairs with AGIN).
//!
//! Spec: monorepo `delivery/AGPK_MATURE_OS_LIFECYCLE_PRODUCT_SPEC_2026-07-12.md` v2.1
//!
//! Channels (first-class only):
//! - `preinstall` — image-baked runtime defaults (e.g. browser)
//! - `agent_package` — public agent package standard (CLI / apt-style)
//!
//! Human approval: session-first, local TTY/desktop fallback; no sensitivity tiers.
//! Unsigned AHCP: install allowed only after explicit checkbox / `y`.
//! Official packages MUST carry AgentNet AHCP Ed25519 signature (`ahcp.signed=true`).

pub mod ahcp_sign;
pub mod approval;
pub mod catalog;
pub mod gate;
pub mod host;
pub mod lifecycle;
pub mod options;
pub mod pack;
pub mod preinstall;
pub mod store;
pub mod types;

pub use approval::{ApprovalChannel, ApprovalRequest, ApprovalResult, Approver};
pub use catalog::{
    apply_agentx_sources_env, discover_default_catalogs, fetch_share_sources_list,
    fetch_share_sources_list_strict, file_sha256_hex, find_share_source, load_catalogs,
    materialize_package_dir, parse_source_ref, rewrite_sample_uris, synthesize_catalog_from_samples,
    SourceRef,
};
pub use gate::{
    ack_unsigned, apply_choice, create_options_gate, make_choice, parse_choice_text,
    render_options_markdown, render_unsigned_prompt, selected_option, GateStore,
};
pub use host::{AhcpHostRegistry, SurfaceRegistration};
pub use types::{AgpkCommandEntry, CommandFaceRegistration};
pub use lifecycle::{AgpkService, LifecycleResult};
pub use options::list_options;
pub use ahcp_sign::{sign_package_dir, verify_package_dir, OFFICIAL_KEY_ID};
pub use pack::{pack_dir, scaffold_sample, validate_package_dir, validate_package_path, write_digests};
pub use preinstall::{discover_preinstalls, PreinstallEntry};
pub use store::AgpkStore;
pub use types::*;
