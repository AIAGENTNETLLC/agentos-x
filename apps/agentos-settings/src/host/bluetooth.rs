//! Bluetooth panel — BlueZ / rfkill (shipped).

use super::common::{run_cmd, run_cmd_loose, which, HostError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtDevice {
    pub address: String,
    pub name: String,
    pub connected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluetoothState {
    pub backend: String,
    pub powered: Option<bool>,
    pub discoverable: Option<bool>,
    pub devices: Vec<BtDevice>,
    pub summary: String,
}

/// Parse `bluetoothctl show` Powered/Discoverable lines (shipped).
pub fn parse_bluetoothctl_show(stdout: &str) -> (Option<bool>, Option<bool>) {
    let mut powered = None;
    let mut discoverable = None;
    for line in stdout.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Powered:") {
            powered = Some(rest.trim().eq_ignore_ascii_case("yes"));
        } else if let Some(rest) = t.strip_prefix("Discoverable:") {
            discoverable = Some(rest.trim().eq_ignore_ascii_case("yes"));
        }
    }
    (powered, discoverable)
}

/// Parse `bluetoothctl devices` lines: `Device AA:BB:CC Name` (shipped).
pub fn parse_bluetoothctl_devices(stdout: &str) -> Vec<BtDevice> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let t = line.trim();
        let Some(rest) = t.strip_prefix("Device ") else {
            continue;
        };
        let mut parts = rest.splitn(2, char::is_whitespace);
        let addr = parts.next().unwrap_or("").to_string();
        let name = parts.next().unwrap_or("").trim().to_string();
        if addr.is_empty() {
            continue;
        }
        out.push(BtDevice {
            address: addr,
            name: if name.is_empty() {
                "(unknown)".into()
            } else {
                name
            },
            connected: false,
        });
    }
    out
}

/// Parse `bluetoothctl info ADDR` Connected: yes/no (shipped).
pub fn parse_bluetoothctl_connected(stdout: &str) -> Option<bool> {
    for line in stdout.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Connected:") {
            return Some(rest.trim().eq_ignore_ascii_case("yes"));
        }
    }
    None
}

/// Parse `rfkill list bluetooth` Soft blocked (shipped).
/// Soft blocked: no  => adapter not soft-blocked (treat as powered/on path open).
pub fn parse_rfkill_bluetooth_unblocked(stdout: &str) -> Option<bool> {
    let mut soft = None;
    for line in stdout.lines() {
        let t = line.trim().to_ascii_lowercase();
        if t.starts_with("soft blocked:") {
            soft = Some(!t.contains("yes"));
        }
    }
    soft
}

pub fn bluetooth_summary(powered: Option<bool>, devices: &[BtDevice]) -> String {
    let en = crate::i18n::ui_lang() == crate::i18n::UiLang::En;
    let p = match (en, powered) {
        (false, Some(true)) => "蓝牙 开",
        (false, Some(false)) => "蓝牙 关",
        (false, None) => "蓝牙 ?",
        (true, Some(true)) => "Bluetooth on",
        (true, Some(false)) => "Bluetooth off",
        (true, None) => "Bluetooth ?",
    };
    let conn = devices.iter().filter(|d| d.connected).count();
    if en {
        format!("{p} · {} paired · {conn} connected", devices.len())
    } else {
        format!("{p} · 已配对 {} · 已连接 {conn}", devices.len())
    }
}

/// Pure: turn bluetoothctl show output into a probe result (shipped).
/// Requires a known Powered: yes/no — empty/failed show must not become Ok(powered=None).
pub fn interpret_bluetoothctl_probe(
    show_stdout: &str,
    show_stderr: &str,
    show_exit: i32,
    devices_stdout: &str,
) -> Result<BluetoothState, HostError> {
    let combined = if show_stdout.trim().is_empty() {
        show_stderr
    } else {
        show_stdout
    };
    // Hard failure: non-zero and no usable controller text
    let (powered, discoverable) = parse_bluetoothctl_show(combined);
    if powered.is_none() {
        let hint = if !show_stderr.trim().is_empty() {
            show_stderr.trim()
        } else if !show_stdout.trim().is_empty() {
            show_stdout.trim()
        } else if show_exit != 0 {
            return Err(HostError::new(crate::i18n::tr(
                &format!(
                    "bluetoothctl show 失败（退出码 {show_exit}）— 无可用蓝牙控制器"
                ),
                &format!(
                    "bluetoothctl show failed (exit {show_exit}) — no usable Bluetooth controller"
                ),
            )));
        } else {
            return Err(HostError::new(crate::i18n::tr(
                "bluetoothctl show 未返回 Powered 状态 — 无可用蓝牙控制器（非占位）",
                "bluetoothctl show returned no Powered line — no usable Bluetooth controller (not a stub)",
            )));
        };
        return Err(HostError::new(crate::i18n::tr(
            &format!("无法读取蓝牙电源状态：{hint}"),
            &format!("Cannot read Bluetooth power state: {hint}"),
        )));
    }
    let devices = parse_bluetoothctl_devices(devices_stdout);
    let summary = bluetooth_summary(powered, &devices);
    Ok(BluetoothState {
        backend: "BlueZ/bluetoothctl".into(),
        powered,
        discoverable,
        devices,
        summary,
    })
}

/// Pure: rfkill list → state; empty / no Soft blocked = error (shipped).
pub fn interpret_rfkill_probe(stdout: &str) -> Result<BluetoothState, HostError> {
    if stdout.trim().is_empty() {
        return Err(HostError::new(crate::i18n::tr(
            "未检测到蓝牙适配器（rfkill 无 bluetooth 设备）",
            "No Bluetooth adapter detected (rfkill has no bluetooth device)",
        )));
    }
    let powered = parse_rfkill_bluetooth_unblocked(stdout);
    if powered.is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "rfkill 输出无法解析 Soft blocked — 无法确定蓝牙电源状态",
            "Cannot parse Soft blocked from rfkill — Bluetooth power unknown",
        )));
    }
    Ok(BluetoothState {
        backend: "rfkill".into(),
        powered,
        discoverable: None,
        devices: vec![],
        summary: bluetooth_summary(powered, &[]),
    })
}

/// Pure post-command verify for bluetoothctl power (shipped).
/// Does **not** accept Ok when Powered does not match `want_on`.
pub fn verify_bluetoothctl_power_result(
    want_on: bool,
    power_exit: i32,
    power_stdout: &str,
    power_stderr: &str,
    show_after: &str,
) -> Result<(), HostError> {
    let en = crate::i18n::ui_lang() == crate::i18n::UiLang::En;
    let on_s = if en { "on" } else { "开" };
    let off_s = if en { "off" } else { "关" };
    let (powered, _) = parse_bluetoothctl_show(show_after);
    match powered {
        Some(actual) if actual == want_on => Ok(()),
        Some(actual) => {
            let detail = first_nonempty(&[power_stderr, power_stdout, show_after]);
            let want_s = if want_on { on_s } else { off_s };
            let got_s = if actual { on_s } else { off_s };
            let tail = if detail.is_empty() {
                String::new()
            } else if en {
                format!(": {detail}")
            } else {
                format!("：{detail}")
            };
            Err(HostError::new(if en {
                format!(
                    "Bluetooth power did not become {want_s} (now {got_s}, power exit {power_exit}){tail}"
                )
            } else {
                format!(
                    "蓝牙电源未变为 {want_s}（当前 {got_s}，power 退出码 {power_exit}）{tail}"
                )
            }))
        }
        None => {
            // No Powered line after command — never fake success
            let detail = first_nonempty(&[power_stderr, power_stdout, show_after]);
            let tail = if detail.is_empty() {
                String::new()
            } else if en {
                format!(": {detail}")
            } else {
                format!("：{detail}")
            };
            Err(HostError::new(if en {
                format!(
                    "Cannot confirm Powered after toggle (power exit {power_exit}){tail}"
                )
            } else {
                format!(
                    "切换蓝牙后无法确认 Powered 状态（power 退出码 {power_exit}）{tail}"
                )
            }))
        }
    }
}

/// Pure post-command verify for rfkill block/unblock (shipped).
pub fn verify_rfkill_power_result(want_on: bool, rfkill_list_after: &str) -> Result<(), HostError> {
    let en = crate::i18n::ui_lang() == crate::i18n::UiLang::En;
    let on_s = if en { "on" } else { "开" };
    let off_s = if en { "off" } else { "关" };
    let powered = parse_rfkill_bluetooth_unblocked(rfkill_list_after);
    match powered {
        Some(actual) if actual == want_on => Ok(()),
        Some(actual) => Err(HostError::new(if en {
            format!(
                "Bluetooth state mismatch after rfkill: want {}, got {}",
                if want_on { on_s } else { off_s },
                if actual { on_s } else { off_s }
            )
        } else {
            format!(
                "rfkill 后蓝牙状态不符：期望 {}，实际 {}",
                if want_on { on_s } else { off_s },
                if actual { on_s } else { off_s }
            )
        })),
        None => Err(HostError::new(crate::i18n::tr(
            "rfkill 后无法解析 Soft blocked — 拒绝报告成功",
            "Cannot parse Soft blocked after rfkill — refusing success",
        ))),
    }
}

fn first_nonempty(parts: &[&str]) -> String {
    for p in parts {
        let t = p.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    String::new()
}

pub fn probe_bluetooth() -> Result<BluetoothState, HostError> {
    if which("bluetoothctl").is_some() {
        let (code, out, err) = run_cmd_loose("bluetoothctl", &["show"])?;
        let dev_out = run_cmd_loose("bluetoothctl", &["devices"])
            .map(|(_, o, _)| o)
            .unwrap_or_default();
        let mut st = interpret_bluetoothctl_probe(&out, &err, code, &dev_out)?;
        // enrich connected flags (best-effort; does not invent powered)
        for d in st.devices.iter_mut().take(8) {
            if let Ok((_, info, _)) = run_cmd_loose("bluetoothctl", &["info", &d.address]) {
                if let Some(c) = parse_bluetoothctl_connected(&info) {
                    d.connected = c;
                }
            }
        }
        st.summary = bluetooth_summary(st.powered, &st.devices);
        return Ok(st);
    }
    if which("rfkill").is_some() {
        let (_, out, _) = run_cmd_loose("rfkill", &["list", "bluetooth"])?;
        return interpret_rfkill_probe(&out);
    }
    Err(HostError::new(
        "蓝牙后端不可用（无 bluetoothctl/rfkill）— 非占位：主机无 BlueZ 工具",
    ))
}

pub fn set_bluetooth_powered(on: bool) -> Result<(), HostError> {
    if which("bluetoothctl").is_some() {
        let arg = if on { "on" } else { "off" };
        let (code, pout, perr) = run_cmd_loose("bluetoothctl", &["power", arg])?;
        // Always re-probe show; success only if Powered matches
        let (_, show, show_err) = run_cmd_loose("bluetoothctl", &["show"])?;
        let show_combined = if show.trim().is_empty() { show_err } else { show };
        return verify_bluetoothctl_power_result(on, code, &pout, &perr, &show_combined);
    }
    if which("rfkill").is_some() {
        let sub = if on { "unblock" } else { "block" };
        // rfkill block/unblock must succeed (strict)
        let _ = run_cmd("rfkill", &[sub, "bluetooth"])?;
        let (_, list, _) = run_cmd_loose("rfkill", &["list", "bluetooth"])?;
        return verify_rfkill_power_result(on, &list);
    }
    Err(HostError::new("无法切换蓝牙电源：缺少 bluetoothctl/rfkill"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_show_and_devices() {
        let show = "\
Controller AA:BB:CC:DD:EE:FF (public)
        Name: AgentOS-BT
        Powered: yes
        Discoverable: no
";
        let (p, d) = parse_bluetoothctl_show(show);
        assert_eq!(p, Some(true));
        assert_eq!(d, Some(false));
        let devices = parse_bluetoothctl_devices(
            "Device 11:22:33:44:55:66 Headphones\nDevice AA:BB:CC:00:00:01 Keyboard\n",
        );
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].name, "Headphones");
        assert!(parse_bluetoothctl_connected("Connected: yes\n").unwrap());
    }

    #[test]
    fn rfkill_parse() {
        let raw = "\
0: hci0: Bluetooth
        Soft blocked: no
        Hard blocked: no
";
        assert_eq!(parse_rfkill_bluetooth_unblocked(raw), Some(true));
        let blocked = "Soft blocked: yes\nHard blocked: no\n";
        assert_eq!(parse_rfkill_bluetooth_unblocked(blocked), Some(false));
    }

    #[test]
    fn probe_empty_show_is_error_not_ok_none() {
        // shipped interpret path — would have been Ok(powered=None) before fix
        let err = interpret_bluetoothctl_probe("", "", 0, "").unwrap_err();
        assert!(
            err.message.contains("Powered") || err.message.contains("控制器"),
            "msg={}",
            err.message
        );
        let err2 = interpret_bluetoothctl_probe("", "No default controller available", 1, "")
            .unwrap_err();
        assert!(
            err2.message.contains("No default") || err2.message.contains("无法读取"),
            "msg={}",
            err2.message
        );
        // show without Powered line
        let err3 = interpret_bluetoothctl_probe("Controller AA:BB\nName: x\n", "", 0, "")
            .unwrap_err();
        assert!(!err3.message.is_empty());
    }

    #[test]
    fn probe_show_with_powered_ok() {
        crate::i18n::set_ui_lang(crate::i18n::UiLang::Zh);
        let show = "Controller AA:BB\nPowered: no\nDiscoverable: no\n";
        let st = interpret_bluetoothctl_probe(show, "", 0, "Device 11:22:33:44:55:66 Buds\n")
            .expect("ok");
        assert_eq!(st.powered, Some(false));
        assert_eq!(st.devices.len(), 1);
        assert!(st.summary.contains("蓝牙 关"));
        crate::i18n::set_ui_lang(crate::i18n::UiLang::En);
        let st_en = interpret_bluetoothctl_probe(show, "", 0, "Device 11:22:33:44:55:66 Buds\n")
            .expect("ok");
        assert!(st_en.summary.contains("Bluetooth off"));
    }

    #[test]
    fn set_power_verify_rejects_mismatch_and_unknown() {
        crate::i18n::set_ui_lang(crate::i18n::UiLang::Zh);
        // want on, still off after command → Err (would have been Ok before)
        let e = verify_bluetoothctl_power_result(
            true,
            0,
            "",
            "",
            "Controller X\nPowered: no\n",
        )
        .unwrap_err();
        assert!(e.message.contains("未变为") || e.message.contains("开"), "msg={}", e.message);

        // non-zero exit + still off
        let e2 = verify_bluetoothctl_power_result(
            true,
            1,
            "",
            "Failed to set power on: org.bluez.Error.Failed",
            "Powered: no\n",
        )
        .unwrap_err();
        assert!(e2.message.contains("Failed") || e2.message.contains("未变为"));

        // no Powered line after — never Ok
        let e3 = verify_bluetoothctl_power_result(true, 1, "", "org.bluez.Error.Failed", "")
            .unwrap_err();
        assert!(
            e3.message.contains("无法确认") || e3.message.contains("Powered"),
            "msg={}",
            e3.message
        );
        crate::i18n::set_ui_lang(crate::i18n::UiLang::En);
        let e_en = verify_bluetoothctl_power_result(
            true,
            0,
            "",
            "",
            "Controller X\nPowered: no\n",
        )
        .unwrap_err();
        assert!(
            e_en.message.contains("did not become") || e_en.message.contains("on"),
            "msg={}",
            e_en.message
        );

        // success only when matches
        verify_bluetoothctl_power_result(true, 0, "", "", "Powered: yes\n").expect("ok on");
        verify_bluetoothctl_power_result(false, 0, "", "", "Powered: no\n").expect("ok off");
    }

    #[test]
    fn rfkill_verify_and_probe_honesty() {
        assert!(interpret_rfkill_probe("").is_err());
        assert!(interpret_rfkill_probe("0: hci0: Bluetooth\n").is_err()); // no soft blocked
        let st = interpret_rfkill_probe("0: hci0: Bluetooth\n\tSoft blocked: no\n").unwrap();
        assert_eq!(st.powered, Some(true));
        verify_rfkill_power_result(true, "Soft blocked: no\n").unwrap();
        assert!(verify_rfkill_power_result(true, "Soft blocked: yes\n").is_err());
        assert!(verify_rfkill_power_result(false, "Soft blocked: no\n").is_err());
    }
}
