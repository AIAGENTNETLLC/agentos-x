//! agentos-kernel — FR-KNL-001 system kernel process (not an App).
//! Listens JSON-RPC on a Unix domain socket; intended under launchd KeepAlive.

use product_agentx::kernel::{listen_uds, KernelService};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

fn default_socket_path() -> PathBuf {
    if let Ok(p) = std::env::var("AGENTOS_KERNEL_SOCK") {
        return PathBuf::from(p);
    }
    let base = std::env::var("XDG_RUNTIME_DIR")
        .or_else(|_| std::env::var("TMPDIR"))
        .unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(base).join("agentos-kernel.sock")
}

fn main() {
    let version = env!("CARGO_PKG_VERSION");
    let sock = default_socket_path();
    let goals_path = std::env::var("AGENTOS_KERNEL_GOALS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            sock.parent()
                .unwrap_or_else(|| std::path::Path::new("/tmp"))
                .join("agentos-kernel-goals.json")
        });
    let svc = Arc::new(
        KernelService::new(format!("agentos-kernel/{version}")).with_goals_path(&goals_path),
    );
    eprintln!(
        "agentos-kernel start version={version} sock={} goals={} (FR-KNL-001)",
        sock.display(),
        goals_path.display()
    );
    let guard = match listen_uds(Arc::clone(&svc), &sock) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("agentos-kernel listen failed: {e}");
            std::process::exit(1);
        }
    };
    // Block until SIGTERM / kill; launchd KeepAlive restarts (FR-KNL-002).
    loop {
        std::thread::sleep(Duration::from_secs(3600));
        let h = svc.health();
        if !h.ok {
            eprintln!("agentos-kernel health not ok; exiting for relaunch");
            break;
        }
        eprintln!(
            "agentos-kernel heartbeat uptime_ms={} active_goals={}",
            h.uptime_ms, h.active_goals
        );
    }
    drop(guard);
}
