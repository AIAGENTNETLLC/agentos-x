//! `agentx upgrade-cancel` — cancel an in-progress update.

use clap::Args;

use super::{connect, print_error};

/// Cancel an in-progress update (only during download phase).
#[derive(Args, Debug)]
pub struct UpgradeCancelArgs {
    /// Skip the confirmation prompt.
    #[arg(long, short = 'y', default_value_t = false)]
    pub yes: bool,
}

/// Run the `upgrade-cancel` subcommand.
pub async fn run(args: &UpgradeCancelArgs) -> i32 {
    if !args.yes {
        eprintln!("This will cancel the in-progress update.");
        eprint!("Continue? [y/N] ");
        eprintln!("\n(hint: use --yes to skip this prompt)");
        return 1;
    }

    let Some(client) = connect().await else {
        return 1;
    };

    eprintln!("Cancelling update...");

    match client.cancel().await {
        Ok(()) => {
            println!("Update cancelled.");
            0
        }
        Err(e) => print_error(&e),
    }
}
