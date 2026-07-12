//! # agpk-sdk
//!
//! Public build-time SDK for **AGPK** (Agent Package) and AHCP surface scaffolds.
//!
//! - Runtime install/uninstall lives in AgentOS X (`product-agentx::agpk`).
//! - This crate is for **vendors and first-party packagers**: create packages that
//!   the runtime can validate and install.
//!
//! Spec: monorepo `delivery/AGPK_MATURE_OS_LIFECYCLE_PRODUCT_SPEC_2026-07-12.md`
//! RFC: `delivery/RFC_AGPK_MATURE_OS_SOFTWARE_SYSTEM_2026-07-12.md`
//!
//! ## Quick start
//!
//! ```no_run
//! use agpk_sdk::{scaffold_package, pack_package, validate_package, ScaffoldOpts};
//! use std::path::Path;
//!
//! let dir = Path::new("/tmp/my-agpk");
//! scaffold_package(dir, &ScaffoldOpts {
//!     id: "vendor.app".into(),
//!     name: "My App".into(),
//!     version: "1.0.0".into(),
//!     signed: false,
//!     vendor_name: "Vendor".into(),
//! }).unwrap();
//! pack_package(dir).unwrap();
//! let report = validate_package(dir).unwrap();
//! assert!(report.ok);
//! ```

mod error;
mod pack;
mod scaffold;
mod surface;
mod types;

pub use error::{AgpkSdkError, Result};
pub use pack::{pack_package, validate_package, write_digests, ValidateReport};
pub use scaffold::{scaffold_package, ScaffoldOpts};
pub use surface::{surface_skeleton, write_surface_scaffold};
pub use types::{
    AgpkManifest, AgpkVendor, AhcpMeta, CliSpec, LifecycleEntry, LifecycleSpec, AGPK_FORMAT_VERSION,
};

/// SDK library version (semver of this crate).
pub const SDK_VERSION: &str = env!("CARGO_PKG_VERSION");
