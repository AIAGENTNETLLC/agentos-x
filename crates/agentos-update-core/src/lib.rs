//! AgentOS X OTA update contract layer.
//!
//! This crate defines the shared schema, state machine, API trait, status
//! objects, and error codes for the full-stack atomic OTA + A/B slot update
//! pipeline. All 22 downstream tasks depend on these contract definitions.
//!
//! Modules:
//! - [`schema`]: composition lock, bundle manifest, slot metadata, package
//!   pins, health contract.
//! - [`state`]: update state machine with legal transition graph.
//! - [`api`]: async API trait for the update service.
//! - [`status`]: live update status object.
//! - [`error`]: unified error code enum shared across UI / CLI / API.

pub mod schema;
pub mod state;
pub mod api;
pub mod status;
pub mod error;
pub mod channel;
pub mod compatibility;
pub mod download;
pub mod runtime_cdn;
pub mod service;
pub mod config_registry;
pub mod migration;
pub mod edition_transition;
