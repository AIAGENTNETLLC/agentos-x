//! `agentx upgrade-check` — check for available OTA updates.

use clap::Args;

use super::{connect, print_error};

/// Check the channel for available updates.
#[derive(Args, Debug)]
pub struct UpgradeCheckArgs {
    /// Channel to check (e.g. "stable", "beta"). If omitted, uses the system default.
    #[arg(long)]
    pub channel: Option<String>,

    /// Output machine-readable JSON instead of human-readable text.
    #[arg(long, default_value_t = false)]
    pub json: bool,
}

/// Run the `upgrade-check` subcommand.
pub async fn run(args: &UpgradeCheckArgs) -> i32 {
    let Some(client) = connect().await else {
        return 1;
    };

    match client.check(args.channel.as_deref()).await {
        Ok(info) => {
            if args.json {
                match serde_json::to_string_pretty(&info) {
                    Ok(s) => println!("{s}"),
                    Err(e) => {
                        eprintln!("error: failed to serialize result: {e}");
                        return 1;
                    }
                }
            } else {
                println!("Update available:");
                println!("  Version:       {}", info.version);
                println!("  Size:          {} bytes", info.size_bytes);
                println!("  Digest:        {}", info.digest);
                println!("  Edition:       {:?}", info.edition);
                println!("  Arch:          {:?}", info.arch);
                println!("  Hardware:      {}", info.hardware_class);
                println!("  Rollback safe: {}", info.rollback_safe);
                println!("  Channel:       {}", info.channel);
                if let Some(notes) = &info.release_notes {
                    println!("  Release notes: {}", notes);
                }
            }
            0
        }
        Err(e) => print_error(&e),
    }
}
