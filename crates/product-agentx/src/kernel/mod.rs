//! AgentOS Desktop α · system **kernel** control surface (not an App).
//!
//! FR: FR-KNL-*, FR-GOL-*, FR-TOL-*, FR-UIP-*, FR-CMP-*, FR-LS-*, FR-LH-*, FR-OBS-001, FR-POL-*
//! DEVPLAN: WP-K0/K1/K2/K3, WP-U0/U2, WP-L1/L2

pub mod abi;
pub mod compose;
pub mod goal_store;
pub mod license;
pub mod listen;
pub mod policy;
pub mod primitives;
pub mod schedule_gate;
pub mod server;
pub mod surface;
pub mod ui_host;

pub use abi::{
    Goal, GoalSource, KernelHealth, OpStatus, TaskTerminal, ToolResult, UiEvent, UiPrimitiveCall,
    UiPrimitiveResult,
};
pub use compose::{compose_goal_plan, ComposePlan};
pub use goal_store::GoalStore;
pub use license::{validate_lh_transition, validate_ls_package, LhDeviceStatus, LsValidation};
pub use listen::{handle_rpc, listen_uds};
pub use policy::{
    may_execute, policy_audit_record, policy_audit_tail, policy_check, policy_check_audited,
    with_execution_approval, PolicyAuditEntry, PolicyDecision, SubjectKind,
};
pub use primitives::{primitive_ids, registry_version, require_primitive, P0_PRIMITIVES};
pub use server::KernelService;
pub use schedule_gate::{goal_id_from_args, may_schedule_goal_id, set_goals_path};
pub use surface::{
    settings_capability_catalog, settings_catalog_entries, surface_b_nav, SurfacePage,
};
pub use ui_host::InProcessUiHost;
