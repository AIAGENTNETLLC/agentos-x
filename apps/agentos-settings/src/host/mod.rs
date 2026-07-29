//! Host adapters for AgentOS Settings panels.
//! Pure parse helpers are unit-tested; live methods call system CLIs/D-Bus.

mod appearance;
mod bluetooth;
mod common;
mod datetime;
mod display;
mod locale;
mod network;
mod power;
mod sound;
mod users;

pub use appearance::*;
pub use bluetooth::*;
pub use common::*;
pub use datetime::*;
pub use display::*;
pub use locale::*;
pub use network::*;
pub use power::*;
pub use sound::*;
pub use users::*;
