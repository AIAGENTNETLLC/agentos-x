//! Kernel listen surface (UDS JSON-RPC) — FR-KNL-004 machine-facing entry.
//! Line-delimited JSON-RPC 2.0 over Unix domain socket.

use super::abi::GoalSource;
use super::policy::SubjectKind;
use super::server::KernelService;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

/// One JSON-RPC request against the shipped KernelService.
pub fn handle_rpc(svc: &KernelService, req: &Value) -> Value {
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let method = req
        .get("method")
        .and_then(|m| m.as_str())
        .unwrap_or("");
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    let result = match method {
        "kernel.health" => Ok(serde_json::to_value(svc.health()).unwrap_or(json!({}))),
        // Machine-readable method table for Surface / agents (FR-KNL-004).
        "kernel.methods.list" => Ok(json!({
            "methods": [
                "kernel.health",
                "kernel.methods.list",
                "kernel.goal.submit",
                "kernel.goal.status",
                "kernel.goal.stop",
                "kernel.goal.list",
                "kernel.goal.may_schedule",
                "kernel.surface.nav",
                "kernel.surface.settings",
                "kernel.policy.check",
                "kernel.policy.audit",
                "kernel.compose.progress",
                "kernel.ui.invoke",
                "kernel.ui.events.poll",
                "kernel.ui.plans.poll",
                "kernel.license.ls_validate",
                "kernel.license.lh_lookup",
            ]
        })),
        "kernel.goal.submit" => {
            let text = params
                .get("text")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string();
            if text.trim().is_empty() {
                Err(("invalid_params", "text required".to_string()))
            } else {
                let now = params
                    .get("now_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let g = svc.submit_goal(text, GoalSource::Api, now);
                Ok(serde_json::to_value(g).unwrap_or(json!({})))
            }
        }
        "kernel.goal.status" => {
            let gid = params.get("id").and_then(|v| v.as_str()).unwrap_or("");
            match svc.goal_status(gid) {
                Some(g) => Ok(serde_json::to_value(g).unwrap_or(json!({}))),
                None => Err(("not_found", format!("goal {gid}"))),
            }
        }
        // FR-GOL-004
        "kernel.goal.stop" => {
            let gid = params.get("id").and_then(|v| v.as_str()).unwrap_or("");
            if gid.is_empty() {
                Err(("invalid_params", "id required".into()))
            } else {
                let reason = params
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("stopped by operator");
                match svc.stop_goal(gid, reason) {
                    Ok(g) => Ok(serde_json::to_value(g).unwrap_or(json!({}))),
                    Err(e) => Err(("stop_failed", e)),
                }
            }
        }
        // FR-SRF-001 workbench
        "kernel.goal.list" => Ok(json!({ "goals": svc.goal_list() })),
        // FR-SRF-001..004 surface catalog only (no tool exec)
        "kernel.surface.nav" => {
            use super::surface::{settings_capability_catalog, surface_b_nav};
            Ok(json!({
                "nav": surface_b_nav(),
                "settings_capabilities": settings_capability_catalog(),
            }))
        }
        "kernel.surface.settings" => {
            use super::surface::{settings_catalog_entries, settings_catalog_version};
            Ok(json!({
                "version": settings_catalog_version(),
                "capabilities": settings_catalog_entries(),
            }))
        }
        "kernel.policy.check" => {
            let subject = match params
                .get("subject")
                .and_then(|v| v.as_str())
                .unwrap_or("agent")
            {
                "human" => SubjectKind::Human,
                _ => SubjectKind::Agent,
            };
            let cap = params
                .get("capability_id")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let ctx = params.get("context").cloned().unwrap_or(json!({}));
            let d = svc.policy_check(subject, cap, &ctx);
            Ok(serde_json::to_value(d).unwrap_or(json!({})))
        }
        // FR-POL-005
        "kernel.policy.audit" => {
            let limit = params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(50) as usize;
            Ok(json!({ "entries": svc.policy_audit(limit) }))
        }
        "kernel.compose.progress" => {
            let text = params
                .get("text")
                .and_then(|t| t.as_str())
                .unwrap_or("show progress of current task");
            let now = params
                .get("now_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            match svc.run_compose_progress_slice(text, now) {
                Ok(run) => Ok(json!({
                    "goal": run.goal,
                    "plan": run.plan,
                    "applied_steps": run.applied_steps,
                    "open_scenes_after": run.open_scenes_after,
                    "host_log": run.host_log,
                    "ui_events": run.events,
                })),
                Err(e) => Err(("compose_failed", e)),
            }
        }
        // FR-UIP-003/004: kernel → UI host primitive invoke
        "kernel.ui.invoke" => {
            use super::abi::UiPrimitiveCall;
            let primitive_id = params
                .get("primitive_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let scene_id = params
                .get("scene_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if primitive_id.is_empty() || scene_id.is_empty() {
                Err(("invalid_params", "primitive_id and scene_id required".into()))
            } else {
                let call = UiPrimitiveCall {
                    primitive_id,
                    args: params.get("args").cloned().unwrap_or(json!({})),
                    scene_id,
                    rev: params.get("rev").and_then(|v| v.as_u64()).unwrap_or(0),
                };
                Ok(serde_json::to_value(svc.ui_invoke(&call)).unwrap_or(json!({})))
            }
        }
        // FR-UIP-005: drain ui.event queue
        "kernel.ui.events.poll" => {
            let limit = params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize;
            let events = svc.ui_poll_events(limit);
            Ok(json!({ "events": events }))
        }
        // FR-UIP: ui-host daemon drains composed plans for AppKit render
        "kernel.ui.plans.poll" => {
            let limit = params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize;
            let plans = svc.ui_plans_poll(limit);
            Ok(json!({
                "plans": plans,
                "pending": svc.ui_plans_pending(),
            }))
        }
        "kernel.goal.may_schedule" => {
            let gid = params.get("id").and_then(|v| v.as_str()).unwrap_or("");
            Ok(json!({
                "id": gid,
                "may_schedule": svc.goal_may_schedule_tools(gid),
            }))
        }
        // FR-LS-002 mechanism only (no production issue)
        "kernel.license.ls_validate" => {
            use super::license::validate_ls_package;
            let pkg = params.get("package").cloned().unwrap_or(params.clone());
            Ok(serde_json::to_value(validate_ls_package(&pkg)).unwrap_or(json!({})))
        }
        "kernel.license.lh_lookup" => {
            use super::license::validate_lh_device_record;
            let dev = params.get("device").cloned().unwrap_or(params.clone());
            match validate_lh_device_record(&dev) {
                Ok(()) => Ok(json!({ "ok": true, "device": dev })),
                Err(e) => Err(("lh_invalid", e)),
            }
        }
        "" => Err(("invalid_request", "method required".into())),
        other => Err(("method_not_found", format!("unknown method {other}"))),
    };

    match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message }
        }),
    }
}

/// Serve one accepted stream (read lines, write responses) until EOF.
pub fn serve_connection<R, W>(svc: &KernelService, reader: R, mut writer: W) -> std::io::Result<()>
where
    R: BufRead,
    W: Write,
{
    for line in reader.lines() {
        let line = line?;
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": "parse_error", "message": e.to_string() }
                });
                writeln!(writer, "{err}")?;
                continue;
            }
        };
        let resp = handle_rpc(svc, &req);
        writeln!(writer, "{resp}")?;
        writer.flush()?;
    }
    Ok(())
}

/// Background UDS server handle (Unix only).
pub struct KernelListenGuard {
    path: PathBuf,
    join: Option<JoinHandle<()>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl KernelListenGuard {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for KernelListenGuard {
    fn drop(&mut self) {
        self.stop
            .store(true, std::sync::atomic::Ordering::SeqCst);
        // Connect once to unblock accept if needed
        #[cfg(unix)]
        {
            let _ = std::os::unix::net::UnixStream::connect(&self.path);
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Start kernel JSON-RPC on a Unix socket path. FR-KNL-004.
#[cfg(unix)]
pub fn listen_uds(
    svc: Arc<KernelService>,
    path: impl Into<PathBuf>,
) -> std::io::Result<KernelListenGuard> {
    use std::os::unix::net::UnixListener;
    let path = path.into();
    let _ = std::fs::remove_file(&path);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let listener = UnixListener::bind(&path)?;
    listener.set_nonblocking(true)?;
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_c = Arc::clone(&stop);
    let path_c = path.clone();
    let join = thread::spawn(move || {
        while !stop_c.load(std::sync::atomic::Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    if stop_c.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    // One connection per thread — Surface + ui-host concurrent clients.
                    let svc = Arc::clone(&svc);
                    let _ = stream.set_nonblocking(false);
                    thread::spawn(move || {
                        match stream.try_clone() {
                            Ok(clone) => {
                                let reader = BufReader::new(clone);
                                let mut writer = stream;
                                let _ = serve_connection(&svc, reader, &mut writer);
                            }
                            Err(_) => {}
                        }
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(_) => break,
            }
        }
        let _ = std::fs::remove_file(&path_c);
    });
    Ok(KernelListenGuard {
        path,
        join: Some(join),
        stop,
    })
}

#[cfg(not(unix))]
pub fn listen_uds(
    _svc: Arc<KernelService>,
    _path: impl Into<PathBuf>,
) -> std::io::Result<KernelListenGuard> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "UDS kernel listen is Unix-only",
    ))
}

/// Client helper for tests: one RPC round-trip over UDS.
#[cfg(unix)]
pub fn rpc_once(path: &Path, req: &Value) -> std::io::Result<Value> {
    use std::os::unix::net::UnixStream;
    let mut stream = UnixStream::connect(path)?;
    writeln!(stream, "{req}")?;
    stream.flush()?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    serde_json::from_str(line.trim())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn fr_knl_004_rpc_health_in_process() {
        let svc = KernelService::new("rpc-test");
        let resp = handle_rpc(
            &svc,
            &json!({"jsonrpc":"2.0","id":1,"method":"kernel.health","params":{}}),
        );
        assert_eq!(resp["result"]["ok"], true);
        assert_eq!(resp["result"]["service"], "agentos-kernel");
    }

    #[test]
    fn fr_knl_004_methods_list() {
        let svc = KernelService::new("rpc-test");
        let resp = handle_rpc(
            &svc,
            &json!({"jsonrpc":"2.0","id":9,"method":"kernel.methods.list","params":{}}),
        );
        let methods = resp["result"]["methods"].as_array().unwrap();
        assert!(methods.iter().any(|m| m == "kernel.goal.stop"));
        assert!(methods.iter().any(|m| m == "kernel.ui.plans.poll"));
        assert!(methods.iter().any(|m| m == "kernel.license.ls_validate"));
    }

    #[test]
    fn fr_pol_rpc_policy_check() {
        let svc = KernelService::new("rpc-test");
        let resp = handle_rpc(
            &svc,
            &json!({
                "jsonrpc":"2.0","id":2,"method":"kernel.policy.check",
                "params":{
                    "subject":"agent",
                    "capability_id":"office.fapiao.invoice.receive",
                    "context":{"commercial_tier":"free","org_seats":1}
                }
            }),
        );
        assert_eq!(resp["result"]["decision"], "deny");
    }

    #[test]
    fn fr_gol_004_rpc_stop_and_list() {
        let svc = KernelService::new("rpc-stop");
        let sub = handle_rpc(
            &svc,
            &json!({
                "jsonrpc":"2.0","id":1,"method":"kernel.goal.submit",
                "params":{"text":"stop me","now_ms":1}
            }),
        );
        let gid = sub["result"]["id"].as_str().unwrap().to_string();
        let stop = handle_rpc(
            &svc,
            &json!({
                "jsonrpc":"2.0","id":2,"method":"kernel.goal.stop",
                "params":{"id": gid, "reason":"test stop"}
            }),
        );
        assert_eq!(stop["result"]["terminal"]["kind"], "stopped");
        let list = handle_rpc(
            &svc,
            &json!({"jsonrpc":"2.0","id":3,"method":"kernel.goal.list","params":{}}),
        );
        let goals = list["result"]["goals"].as_array().unwrap();
        assert!(goals.iter().any(|g| g["id"] == gid));
        let nav = handle_rpc(
            &svc,
            &json!({"jsonrpc":"2.0","id":4,"method":"kernel.surface.nav","params":{}}),
        );
        assert!(nav["result"]["nav"].as_array().unwrap().len() >= 3);
    }

    /// FR-UIP-005 via JSON-RPC: open + button → events.poll
    #[test]
    fn fr_uip_005_rpc_ui_invoke_and_poll_events() {
        let svc = KernelService::new("rpc-ui");
        let open = handle_rpc(
            &svc,
            &json!({
                "jsonrpc":"2.0","id":10,"method":"kernel.ui.invoke",
                "params":{
                    "primitive_id":"surface.open",
                    "scene_id":"rpc-s",
                    "rev":1,
                    "args":{"title":"t"}
                }
            }),
        );
        assert_eq!(open["result"]["status"], "ok");

        let btn = handle_rpc(
            &svc,
            &json!({
                "jsonrpc":"2.0","id":11,"method":"kernel.ui.invoke",
                "params":{
                    "primitive_id":"button.action",
                    "scene_id":"rpc-s",
                    "rev":2,
                    "args":{"action_id":"continue"}
                }
            }),
        );
        assert_eq!(btn["result"]["status"], "ok");

        let poll = handle_rpc(
            &svc,
            &json!({
                "jsonrpc":"2.0","id":12,"method":"kernel.ui.events.poll",
                "params":{"limit":0}
            }),
        );
        let events = poll["result"]["events"].as_array().expect("events array");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["kind"], "button.press");
        assert_eq!(events[0]["payload"]["action_id"], "continue");
    }

    #[test]
    #[cfg(unix)]
    fn fr_knl_004_uds_health_goal_compose() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("kernel.sock");
        let svc = Arc::new(KernelService::new("uds-test"));
        let guard = listen_uds(Arc::clone(&svc), &sock).expect("listen");
        // wait until socket exists
        for _ in 0..50 {
            if sock.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let health = rpc_once(
            &sock,
            &json!({"jsonrpc":"2.0","id":1,"method":"kernel.health","params":{}}),
        )
        .expect("health rpc");
        assert_eq!(health["result"]["ok"], true);

        let sub = rpc_once(
            &sock,
            &json!({
                "jsonrpc":"2.0","id":2,"method":"kernel.goal.submit",
                "params":{"text":"uds goal","now_ms":9}
            }),
        )
        .expect("submit");
        let gid = sub["result"]["id"].as_str().unwrap().to_string();
        assert!(gid.starts_with("goal-"));

        let compose = rpc_once(
            &sock,
            &json!({
                "jsonrpc":"2.0","id":3,"method":"kernel.compose.progress",
                "params":{"text":"show progress of current task","now_ms":10}
            }),
        )
        .expect("compose");
        assert_eq!(
            compose["result"]["goal"]["terminal"]["kind"],
            "success"
        );
        let applied = compose["result"]["applied_steps"].as_u64().unwrap_or(0);
        assert!(applied >= 3, "compose must apply host steps, got {applied}");
        assert_eq!(compose["result"]["open_scenes_after"], 0);
        let log = compose["result"]["host_log"].as_array().expect("host_log");
        assert!(log.iter().any(|e| e["primitive_id"] == "progress.set"));
        drop(guard);
    }
}
