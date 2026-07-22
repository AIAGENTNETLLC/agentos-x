//! `agentx upgrade-diagnostics` — show a detailed failure report.

use clap::Args;

use super::{connect, print_error};

/// Show a detailed failure report for a specific update attempt.
#[derive(Args, Debug)]
pub struct UpgradeDiagnosticsArgs {
    /// Update attempt ID (from `upgrade-history`).
    #[arg(long)]
    pub id: String,

    /// Output machine-readable JSON instead of human-readable text.
    #[arg(long, default_value_t = false)]
    pub json: bool,
}

/// Run the `upgrade-diagnostics` subcommand.
pub async fn run(args: &UpgradeDiagnosticsArgs) -> i32 {
    let Some(client) = connect().await else {
        return 1;
    };

    match client.get_failure_report(&args.id).await {
        Ok(report) => {
            if args.json {
                match serde_json::to_string_pretty(&report) {
                    Ok(s) => println!("{s}"),
                    Err(e) => {
                        eprintln!("error: failed to serialize report: {e}");
                        return 1;
                    }
                }
            } else {
                println!("Failure Report: {}", report.id);
                println!("  Version:          {}", report.version);
                println!("  Phase:            {}", report.phase.as_str());
                println!("  Error code:       {:?}", report.error_code);
                println!("  Error message:    {}", report.error_message);
                println!("  Timestamp:        {}", report.timestamp);
                if let Some(slot) = &report.slot {
                    println!("  Slot:             {:?}", slot);
                }
                println!("  Rollback triggered: {}", report.rollback_triggered);
                if let Some(details) = &report.details {
                    println!("  Details:          {}", details);
                }
            }
            0
        }
        Err(e) => print_error(&e),
    }
}
