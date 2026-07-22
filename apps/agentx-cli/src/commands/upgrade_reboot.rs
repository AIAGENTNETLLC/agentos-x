//! `agentx upgrade-reboot` — request a reboot into the new slot.

use clap::Args;

use super::{connect, print_error};

/// Request a reboot into the newly installed slot.
#[derive(Args, Debug)]
pub struct UpgradeRebootArgs {
    /// Skip the confirmation prompt.
    #[arg(long, short = 'y', default_value_t = false)]
    pub yes: bool,
}

/// Run the `upgrade-reboot` subcommand.
pub async fn run(args: &UpgradeRebootArgs) -> i32 {
    if !args.yes {
        eprintln!("This will reboot the system into the new slot.");
        eprint!("Continue? [y/N] ");
        // In a real CLI we'd read from stdin; for now require --yes.
        eprintln!("\n(hint: use --yes to skip this prompt)");
        return 1;
    }

    let Some(client) = connect().await else {
        return 1;
    };

    eprintln!("Requesting reboot into new slot...");

    match client.request_reboot().await {
        Ok(()) => {
            println!("Reboot requested. The system will reboot into the new slot.");
            0
        }
        Err(e) => print_error(&e),
    }
}
