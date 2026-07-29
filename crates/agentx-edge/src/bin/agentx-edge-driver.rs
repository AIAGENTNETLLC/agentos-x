//! AGPK process-driver entry for IoT/edge packages.
//!
//! Env (from `agpk.invoke`):
//! - `AGPK_EDGE_OP` — list|read|write|acl_get|acl_set|subscribe
//! - `AGPK_INVOKE_ARGS_JSON` — JSON object
//! - `AGPK_PACKAGE_ID`, `AGPK_COMMAND_ID`, `AGPK_INSTALL_ROOT`
//!
//! Config:
//! - `EDGE_TRANSPORT` = sim|mqtt|coap|mqtt_prefer
//! - `EDGE_MQTT_URL`, `EDGE_COAP_HOST`, `EDGE_PROFILE`, `EDGE_ACTOR_GROUP`

use agentx_edge::{
    config::{EdgeConfig, IndustrialMode},
    device::DeviceOp,
    DeviceService, EDGE_VERSION,
};
use clap::Parser;
use serde_json::json;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "agentx-edge-driver", version = EDGE_VERSION)]
struct Cli {
    /// Edge op (overrides AGPK_EDGE_OP).
    #[arg(default_value = "")]
    op: String,

    /// Config JSON path (edge.json).
    #[arg(long, env = "EDGE_CONFIG")]
    config: Option<PathBuf>,

    /// Profile JSON path.
    #[arg(long, env = "EDGE_PROFILE")]
    profile: Option<PathBuf>,

    /// Extra JSON args (merged under AGPK_INVOKE_ARGS_JSON).
    #[arg(long)]
    args: Option<String>,

    /// industrial mode: lab|sim|production
    #[arg(long, env = "EDGE_MODE")]
    mode: Option<String>,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let mut cfg = match EdgeConfig::load(cli.config.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            fail_exit(&e.to_string(), "config");
        }
    };
    if let Some(p) = cli.profile {
        cfg.profile_path = Some(p);
    }
    if let Some(m) = cli.mode.as_deref() {
        cfg.industrial_mode = IndustrialMode::parse(m);
        cfg.apply_mode_defaults();
    }
    // Prefer package-local profile next to install root
    if cfg.profile_path.is_none() {
        if let Ok(root) = std::env::var("AGPK_INSTALL_ROOT") {
            let cand = PathBuf::from(&root).join("device-profile.json");
            if cand.is_file() {
                cfg.profile_path = Some(cand);
            }
            let cand2 = PathBuf::from(&root).join("edge.json");
            if cand2.is_file() && cli.config.is_none() {
                if let Ok(c2) = EdgeConfig::load(Some(&cand2)) {
                    cfg = c2;
                    cfg.apply_env();
                }
            }
        }
    }

    let op_raw = if !cli.op.is_empty() {
        cli.op.clone()
    } else {
        std::env::var("AGPK_EDGE_OP")
            .or_else(|_| std::env::var("AGPK_COMMAND_ID"))
            .unwrap_or_else(|_| "list".into())
    };
    let op = DeviceOp::parse(&op_raw);

    let mut args = if let Ok(raw) = std::env::var("AGPK_INVOKE_ARGS_JSON") {
        serde_json::from_str(&raw).unwrap_or(json!({}))
    } else {
        json!({})
    };
    if let Some(extra) = cli.args.as_deref() {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(extra) {
            if let (Some(a), Some(b)) = (args.as_object_mut(), v.as_object()) {
                for (k, val) in b {
                    a.insert(k.clone(), val.clone());
                }
            }
        }
    }

    let svc = match DeviceService::from_config(cfg) {
        Ok(s) => s,
        Err(e) => fail_exit(&e.to_string(), e.code()),
    };

    let result = svc.execute(op, &args).await;
    // Print single-line JSON for agpk.invoke stdout capture
    println!("{}", result.to_json());
    if result.ok {
        std::process::exit(0);
    } else {
        std::process::exit(2);
    }
}

fn fail_exit(msg: &str, code: &str) -> ! {
    println!(
        "{}",
        json!({
            "ok": false,
            "error": msg,
            "error_code": code,
            "driver": "agentx_edge_transport",
            "edge_version": EDGE_VERSION,
        })
    );
    std::process::exit(2);
}
