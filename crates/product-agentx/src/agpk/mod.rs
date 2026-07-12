//! AGPK — Agent Package lifecycle facade (pairs with AGIN).
//!
//! Spec: monorepo `delivery/AGPK_AHCP_SOFTWARE_LIFECYCLE_SPEC_2026-07-11.md`
//!
//! Channels (first-class only):
//! - `preinstall` — image-baked runtime defaults (e.g. browser)
//! - `agent_package` — public agent package standard (CLI / apt-style)
//!
//! Human approval: session-first, local TTY/desktop fallback; no sensitivity tiers.
//! Unsigned AHCP: install allowed only after explicit checkbox / `y`.

pub mod approval;
pub mod host;
pub mod lifecycle;
pub mod pack;
pub mod preinstall;
pub mod store;
pub mod types;

pub use approval::{ApprovalChannel, ApprovalRequest, ApprovalResult, Approver};
pub use host::{AhcpHostRegistry, SurfaceRegistration};
pub use lifecycle::{AgpkService, LifecycleResult};
pub use pack::{pack_dir, validate_package_dir, validate_package_path};
pub use preinstall::{discover_preinstalls, PreinstallEntry};
pub use store::AgpkStore;
pub use types::*;
