//! Host adapters for AgentOS Settings panels.
//! Pure parse helpers are unit-tested; live methods call system CLIs/D-Bus.

mod appearance;
mod bluetooth;
mod common;
mod datetime;
mod display;
mod input_method;
mod locale;
mod network;
mod ota;
mod peripherals;
mod power;
mod sound;
mod sysinfo;
mod users;

pub use appearance::*;
pub use bluetooth::*;
pub use common::*;
pub use datetime::*;
pub use display::*;
pub use input_method::*;
pub use locale::*;
pub use network::*;
pub use ota::*;
pub use peripherals::*;
pub use power::*;
pub use sound::*;
pub use sysinfo::*;
pub use users::*;
