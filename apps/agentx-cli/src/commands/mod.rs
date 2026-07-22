//! CLI subcommands for `agentx upgrade *` — D-Bus backed OTA operations.
//!
//! These modules provide clap-based subcommand structs and handler functions
//! that talk to `agentos-updated` via the
//! [`UpgradeDbusClient`](product_agentx::upgrade_dbus_client::UpgradeDbusClient).
//!
//! Each module exports:
//! - A clap `Args` struct for the subcommand's CLI arguments.
//! - A `run` async function that connects to the daemon and executes the
//!   operation, returning an exit code.
//!
//! # Subcommands
//!
//! | Command | D-Bus method | Description |
//! |---------|-------------|-------------|
//! | `upgrade-check` | `Check` | Check for available updates. |
//! | `upgrade-download` | `Download` | Download the update bundle. |
//! | `upgrade-install` | `Install` | Install the bundle to the inactive slot. |
//! | `upgrade-status` | `GetStatus` | Show the current update status. |
//! | `upgrade-reboot` | `RequestReboot` | Reboot into the new slot. |
//! | `upgrade-history` | `GetHistory` | Show recent update history. |
//! | `upgrade-diagnostics` | `GetFailureReport` | Show a failure report. |
//! | `upgrade-cancel` | `Cancel` | Cancel an in-progress download. |

pub mod upgrade_cancel;
pub mod upgrade_check;
pub mod upgrade_diagnostics;
pub mod upgrade_download;
pub mod upgrade_history;
pub mod upgrade_install;
pub mod upgrade_reboot;
pub mod upgrade_status;

use product_agentx::upgrade_dbus_client::UpgradeDbusClient;

/// Connect to the `agentos-updated` D-Bus service.
///
/// Shared by all subcommand handlers. Prints a user-friendly error message
/// on failure.
pub async fn connect() -> Option<UpgradeDbusClient> {
    match UpgradeDbusClient::connect().await {
        Ok(client) => Some(client),
        Err(e) => {
            eprintln!("error: cannot connect to agentos-updated: {e}");
            eprintln!("hint: is the agentos-updated.service running?");
            None
        }
    }
}

/// Print an error from an [`UpdateError`](agentos_update_core::error::UpdateError)
/// and return the appropriate exit code.
pub fn print_error(e: &agentos_update_core::error::UpdateError) -> i32 {
    eprintln!("error: [{:?}] {}", e.code, e.message);
    e.code.exit_code()
}
