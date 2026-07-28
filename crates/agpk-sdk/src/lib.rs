//! # agpk-sdk
//!
//! Public build-time SDK for **AGPK** (Agent Package) and AHCP surface scaffolds.
//!
//! - Runtime install/uninstall lives in AgentOS X (`product-agentx::agpk`).
//! - This crate enforces **C1–C4 packaging gates**: command face, usage guidance,
//!   optional **IoT/edge `device_face`**, `package_kind`, `locale`.
//!
//! Spec: monorepo `delivery/SPEC_AGPK_协议完善_C1C4与IoT边缘接入_2026-07-28.md`
//! Product: monorepo `delivery/AGPK_AGENT优先与官方包标准_2026-07-13.md`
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
//!     capability_domain: "software".into(),
//!     package_kind: "core".into(),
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
pub use pack::{pack_package, validate_package, write_digests, ValidateReport, REQUIRED_FILES};
pub use scaffold::{scaffold_package, ScaffoldOpts};
pub use surface::{surface_skeleton, write_surface_scaffold};
pub use types::{
    AgpkManifest, AgpkVendor, AhcpMeta, CliSpec, DependEntry, EdgePackageMeta, LifecycleEntry,
    LifecycleSpec, LocaleSpec, ALLOWED_DRIVER_KINDS, EDGE_DRIVERS, PROCESS_LIKE_DRIVERS,
    AGPK_FORMAT_VERSION,
};

/// SDK library version (semver of this crate).
pub const SDK_VERSION: &str = env!("CARGO_PKG_VERSION");
