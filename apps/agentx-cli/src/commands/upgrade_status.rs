//! `agentx upgrade-status` — show the current update status.

use clap::Args;

use super::{connect, print_error};

/// Show the current OTA update status.
#[derive(Args, Debug)]
pub struct UpgradeStatusArgs {
    /// Output machine-readable JSON instead of human-readable text.
    #[arg(long, default_value_t = false)]
    pub json: bool,
}

/// Run the `upgrade-status` subcommand.
pub async fn run(args: &UpgradeStatusArgs) -> i32 {
    let Some(client) = connect().await else {
        return 1;
    };

    match client.get_status().await {
        Ok(status) => {
            if args.json {
                match serde_json::to_string_pretty(&status) {
                    Ok(s) => println!("{s}"),
                    Err(e) => {
                        eprintln!("error: failed to serialize status: {e}");
                        return 1;
                    }
                }
            } else {
                println!("Update Status:");
                println!("  Current version: {}", status.current_version);
                if let Some(target) = &status.target_version {
                    println!("  Target version:   {}", target);
                }
                if let Some(prev) = &status.previous_version {
                    println!("  Previous version: {}", prev);
                }
                println!("  Current slot:     {:?}", status.current_slot);
                if let Some(slot) = &status.target_slot {
                    println!("  Target slot:      {:?}", slot);
                }
                println!("  Phase:            {}", status.phase.as_str());
                if let Some(p) = status.progress {
                    println!("  Progress:         {:.0}%", p * 100.0);
                }
                if let Some(total) = status.bytes_total {
                    println!("  Download:         {} / {} bytes",
                        status.bytes_done.unwrap_or(0), total);
                }
                if status.reboot_required {
                    println!("  Reboot required:  yes");
                }
                if !status.health_gates.is_empty() {
                    println!("  Health gates:");
                    for gate in &status.health_gates {
                        let status_str = if gate.passed { "PASS" } else { "FAIL" };
                        println!("    {} [{}]", gate.gate_name, status_str);
                    }
                }
                if let Some(err_code) = &status.last_error_code {
                    println!("  Last error:       {:?}", err_code);
                }
                if let Some(err_msg) = &status.last_error_message {
                    println!("  Error detail:     {}", err_msg);
                }
            }
            0
        }
        Err(e) => print_error(&e),
    }
}
