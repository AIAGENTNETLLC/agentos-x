//! Service-layer integration: state machine, preflight, RAUC client, evidence,
//! and the orchestrator that wires them together behind the API trait.
//!
//! These modules are consumed by the `agentos-updated` daemon (apps/) and the
//! `agentos-boot-commit` first-boot service. The contract layer (crate root)
//! depends only on the schema / state / api / status / error / channel /
//! compatibility / download modules; the `service` module is the integration
//! layer above them.
//!
//! ## Modules
//!
//! | Module           | Responsibility                                       |
//! |------------------|------------------------------------------------------|
//! | [`state_machine`]| Persistent (state, status) pair + atomic save/load.  |
//! | [`preflight`]    | Pre-install space / power / network / disk gates.    |
//! | [`rauc_client`]  | D-Bus client for RAUC install / status / mark-good.  |
//! | [`evidence`]     | Seven-layer structured evidence collector.           |
//! | [`orchestrator`] | `AgentosUpdateApi` implementation wiring it all.     |

pub mod state_machine;
pub mod preflight;
pub mod rauc_client;
pub mod evidence;
pub mod orchestrator;
