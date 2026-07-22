//! `agentx upgrade-install` — install the downloaded bundle to the inactive slot.

use clap::Args;

use super::{connect, print_error};

/// Install the downloaded bundle into the inactive A/B slot.
#[derive(Args, Debug)]
pub struct UpgradeInstallArgs {
    /// Version to install (e.g. "1.2.0"). If omitted, installs the downloaded version.
    #[arg(long)]
    pub version: Option<String>,
}

/// Run the `upgrade-install` subcommand.
pub async fn run(args: &UpgradeInstallArgs) -> i32 {
    let Some(client) = connect().await else {
        return 1;
    };

    let version_desc = args.version.as_deref().unwrap_or("downloaded");
    eprintln!("Installing update ({version_desc}) to inactive slot...");

    match client.install(args.version.as_deref()).await {
        Ok(()) => {
            println!("Install completed. The system is ready to reboot.");
            println!("Run 'agentx upgrade-reboot' to reboot into the new slot.");
            0
        }
        Err(e) => print_error(&e),
    }
}
