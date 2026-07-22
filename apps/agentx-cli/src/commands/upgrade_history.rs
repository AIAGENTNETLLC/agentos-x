//! `agentx upgrade-history` — show recent update history.

use clap::Args;

use super::{connect, print_error};

/// Show recent update history entries.
#[derive(Args, Debug)]
pub struct UpgradeHistoryArgs {
    /// Maximum number of entries to show (default 10).
    #[arg(long, default_value_t = 10)]
    pub limit: u32,

    /// Output machine-readable JSON instead of human-readable text.
    #[arg(long, default_value_t = false)]
    pub json: bool,
}

/// Run the `upgrade-history` subcommand.
pub async fn run(args: &UpgradeHistoryArgs) -> i32 {
    let Some(client) = connect().await else {
        return 1;
    };

    match client.get_history(args.limit).await {
        Ok(entries) => {
            if args.json {
                match serde_json::to_string_pretty(&entries) {
                    Ok(s) => println!("{s}"),
                    Err(e) => {
                        eprintln!("error: failed to serialize history: {e}");
                        return 1;
                    }
                }
            } else if entries.is_empty() {
                println!("No update history.");
            } else {
                println!("Update History ({} entries):", entries.len());
                println!("{:-<60}", "");
                for entry in &entries {
                    let status = if entry.success { "OK" } else { "FAILED" };
                    println!("  [{}] {}", status, entry.id);
                    println!("    Version:     {} → {}", 
                        entry.previous_version.as_deref().unwrap_or("?"),
                        entry.version);
                    println!("    Phase:       {}", entry.phase.as_str());
                    println!("    Started:     {}", entry.started_at);
                    if let Some(finished) = &entry.finished_at {
                        println!("    Finished:    {}", finished);
                    }
                    if let Some(code) = &entry.error_code {
                        println!("    Error code:  {:?}", code);
                    }
                    if let Some(msg) = &entry.error_message {
                        println!("    Error:       {}", msg);
                    }
                    println!();
                }
            }
            0
        }
        Err(e) => print_error(&e),
    }
}
