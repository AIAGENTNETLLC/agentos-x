//! # agentx-edge
//!
//! AgentOS X **edge transport** library for AGPK IoT packages.
//!
//! - **MQTT** (`rumqttc`) and **CoAP** (`coap-lite` + UDP) clients
//! - Unified **device face** ops: `list` / `read` / `write` / `acl_get` / `acl_set` / `subscribe`
//! - Aligns with monorepo
//!   `delivery/SPEC_AGPK_协议完善_C1C4与IoT边缘接入_2026-07-28.md`
//!   and invoke env `AGPK_EDGE_OP` / `AGPK_INVOKE_ARGS_JSON`.
//!
//! Official sample profile: **Siemens S7-1500** tag map over MQTT/CoAP gateway
//! (`profile=siemens_s7_1500`). Humanoid MCU reuses the same stack with a
//! different profile JSON.

pub mod acl;
pub mod coap_client;
pub mod config;
pub mod device;
pub mod error;
pub mod mqtt_client;
pub mod profiles;
pub mod sim;

pub use acl::AclPolicy;
pub use config::{EdgeConfig, TransportMode};
pub use device::{DeviceOp, DeviceService, EdgeResult};
pub use error::{EdgeError, Result};
pub use profiles::DeviceProfile;

/// Library version.
pub const EDGE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Normalize AGPK command id or raw op string → [`DeviceOp`].
pub fn normalize_edge_op(command_or_op: &str) -> DeviceOp {
    DeviceOp::parse(command_or_op)
}
