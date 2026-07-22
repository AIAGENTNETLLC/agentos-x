//! `agentx upgrade-download` — download the OTA bundle.

use clap::Args;

use super::{connect, print_error};

/// Download the update bundle for a specific version (or latest).
#[derive(Args, Debug)]
pub struct UpgradeDownloadArgs {
    /// Version to download (e.g. "1.2.0"). If omitted, downloads the latest.
    #[arg(long)]
    pub version: Option<String>,
}

/// Run the `upgrade-download` subcommand.
pub async fn run(args: &UpgradeDownloadArgs) -> i32 {
    let Some(client) = connect().await else {
        return 1;
    };

    let version_desc = args.version.as_deref().unwrap_or("latest");
    eprintln!("Downloading update ({version_desc})...");

    match client.download(args.version.as_deref()).await {
        Ok(()) => {
            println!("Download completed successfully.");
            0
        }
        Err(e) => print_error(&e),
    }
}
