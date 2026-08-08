//! OTA daemon probing — agentos-updated D-Bus (gdbus/busctl)，E-9 超时纪律在此层。
//! 从 main.rs 迁入（M2：后台轮询 worker 直接调用 host 层，UI 线程零阻塞）。

use std::process::Command;

use serde_json::Value;

use super::common::which;
use crate::ota_logic::extract_gdbus_string;

pub fn dbus_check() -> Result<Value, String> {
    dbus_call_string("Check")
}

pub fn dbus_download() -> Result<(), String> {
    let _ = dbus_call_raw("Download")?;
    Ok(())
}

pub fn dbus_get_status() -> Result<Value, String> {
    dbus_call_string("GetStatus")
}

fn dbus_call_string(method: &str) -> Result<Value, String> {
    let out = dbus_call_raw(method)?;
    let json_str = extract_gdbus_string(&out).ok_or_else(|| {
        crate::i18n::tr(
            &format!(
                "无法解析 D-Bus 响应（agentos-updated 是否在运行？）: {}",
                truncate(&out, 160)
            ),
            &format!(
                "Cannot parse D-Bus response (is agentos-updated running?): {}",
                truncate(&out, 160)
            ),
        )
    })?;
    serde_json::from_str(&json_str).map_err(|e| {
        crate::i18n::tr(
            &format!("JSON 解析失败: {e}"),
            &format!("JSON parse failed: {e}"),
        )
    })
}

fn dbus_call_raw(method: &str) -> Result<String, String> {
    if which("gdbus").is_none() && which("busctl").is_none() {
        return Err(crate::i18n::tr(
            "系统缺少 gdbus/busctl",
            "gdbus/busctl not found on system",
        ));
    }
    // E-20260802: agentos-updated crash-loop (226/NAMESPACE) makes bare gdbus block the
    // UI thread on SystemUpdate page (poll every 2s) → panel freezes. Cap wait at 3s.
    let use_timeout = which("timeout").is_some();
    let map_fail = |status: std::process::ExitStatus, stderr: &[u8], stdout: &[u8]| -> String {
        let code = status.code().unwrap_or(-1);
        if code == 124 {
            return crate::i18n::tr(
                "系统更新服务无响应（超时）。请检查 agentos-updated 是否运行。",
                "System update service timed out. Check whether agentos-updated is running.",
            );
        }
        let err = String::from_utf8_lossy(stderr);
        let out = String::from_utf8_lossy(stdout);
        if !err.trim().is_empty() {
            err.trim().to_string()
        } else if !out.trim().is_empty() {
            out.trim().to_string()
        } else {
            crate::i18n::tr(
                "系统更新服务不可用（agentos-updated 未就绪）",
                "System update service unavailable (agentos-updated not ready)",
            )
        }
    };

    if which("gdbus").is_some() {
        let mut cmd = if use_timeout {
            let mut c = Command::new("timeout");
            c.args(["3", "gdbus"]);
            c
        } else {
            Command::new("gdbus")
        };
        cmd.args([
            "call",
            "--system",
            "--dest",
            "cloud.aiagentnet.UpdateManager",
            "--object-path",
            "/cloud/aiagentnet/UpdateManager",
            "--method",
            &format!("cloud.aiagentnet.UpdateManager.{method}"),
        ]);
        if method == "Check" || method == "Download" || method == "Install" {
            cmd.arg("");
        }
        let output = cmd.output().map_err(|e| {
            crate::i18n::tr(
                &format!("gdbus 执行失败: {e}"),
                &format!("gdbus failed: {e}"),
            )
        })?;
        if !output.status.success() {
            return Err(map_fail(output.status, &output.stderr, &output.stdout));
        }
        return Ok(String::from_utf8_lossy(&output.stdout).to_string());
    }

    let mut cmd = if use_timeout {
        let mut c = Command::new("timeout");
        c.args(["3", "busctl"]);
        c
    } else {
        Command::new("busctl")
    };
    cmd.args([
        "--system",
        "call",
        "cloud.aiagentnet.UpdateManager",
        "/cloud/aiagentnet/UpdateManager",
        "cloud.aiagentnet.UpdateManager",
        method,
    ]);
    if method == "Check" || method == "Download" || method == "Install" {
        cmd.args(["s", ""]);
    }
    let output = cmd.output().map_err(|e| {
        crate::i18n::tr(
            &format!("busctl 执行失败: {e}"),
            &format!("busctl failed: {e}"),
        )
    })?;
    if !output.status.success() {
        return Err(map_fail(output.status, &output.stderr, &output.stdout));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let t: String = s.chars().take(n).collect();
        format!("{t}…")
    }
}
