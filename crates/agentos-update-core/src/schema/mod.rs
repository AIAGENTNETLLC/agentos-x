//! Schema definitions for OTA update artifacts.
//!
//! Each submodule corresponds to a JSON contract file consumed or produced by
//! the update pipeline:
//!
//! | Module              | Artifact                    |
//! |---------------------|-----------------------------|
//! | [`composition`]     | `composition.lock.json`     |
//! | [`bundle`]          | RAUC bundle manifest (ext.) |
//! | [`slot`]            | slot metadata               |
//! | [`package_pins`]    | `package-pins.json`         |
//! | [`health_contract`] | `health-contract.json`      |

pub mod composition;
pub mod bundle;
pub mod slot;
pub mod package_pins;
pub mod health_contract;
