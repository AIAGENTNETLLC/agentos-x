//! # agentx-edge
//!
//! Industrial **tag bus** stack for AGPK IoT packages (production-oriented).
//!
//! - MQTT (primary) + CoAP + offline sim
//! - Tag value envelope `agpk.edge.tag-value.v1`
//! - Write confirmation `agpk.edge.write-ack.v1`
//! - Health / production fail-closed mode
//!
//! Spec: monorepo `delivery/SPEC_AGPK_Edge_工业生产就绪_标签总线_2026-07-29.md`

pub mod acl;
pub mod audit;
pub mod coap_client;
pub mod config;
pub mod device;
pub mod envelope;
pub mod error;
pub mod mqtt_client;
pub mod profiles;
pub mod sim;

pub use acl::AclPolicy;
pub use config::{EdgeConfig, IndustrialMode, TransportMode};
pub use device::{DeviceOp, DeviceService, EdgeResult};
pub use envelope::{TagQuality, TagValue, WriteAck};
pub use error::{EdgeError, Result};
pub use profiles::DeviceProfile;

pub const EDGE_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn normalize_edge_op(command_or_op: &str) -> DeviceOp {
    DeviceOp::parse(command_or_op)
}
