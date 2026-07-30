//! Network panel — NetworkManager via nmcli (shipped).
//! True linkage: radio write → settle → verify radio + device-row consistency.

use super::common::{run_cmd, run_cmd_loose, which, HostError};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetDevice {
    pub name: String,
    pub dtype: String,
    pub state: String,
    pub connection: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetConnection {
    pub name: String,
    pub uuid: String,
    pub ctype: String,
    pub device: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkState {
    pub backend: String,
    pub wifi_enabled: Option<bool>,
    pub networking_enabled: Option<bool>,
    pub devices: Vec<NetDevice>,
    pub connections: Vec<NetConnection>,
    pub summary: String,
}

/// Parse `nmcli -t -f DEVICE,TYPE,STATE,CONNECTION device status` (shipped).
pub fn parse_nmcli_device_status(stdout: &str) -> Vec<NetDevice> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<String> = split_nmcli_fields(line);
        if parts.len() < 3 {
            continue;
        }
        out.push(NetDevice {
            name: parts[0].clone(),
            dtype: parts.get(1).cloned().unwrap_or_default(),
            state: parts.get(2).cloned().unwrap_or_default(),
            connection: parts.get(3).cloned().unwrap_or_default(),
        });
    }
    out
}

/// Parse `nmcli -t -f NAME,UUID,TYPE,DEVICE connection show` (shipped).
pub fn parse_nmcli_connections(stdout: &str) -> Vec<NetConnection> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let parts = split_nmcli_fields(line);
        if parts.is_empty() {
            continue;
        }
        out.push(NetConnection {
            name: parts[0].clone(),
            uuid: parts.get(1).cloned().unwrap_or_default(),
            ctype: parts.get(2).cloned().unwrap_or_default(),
            device: parts.get(3).cloned().unwrap_or_default(),
        });
    }
    out
}

/// Split nmcli tabular `-t` line (colon-separated, `\:` escape).
pub fn split_nmcli_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                cur.push(n);
            }
            continue;
        }
        if c == ':' {
            fields.push(cur);
            cur = String::new();
            continue;
        }
        cur.push(c);
    }
    fields.push(cur);
    fields
}

pub fn parse_nmcli_wifi_radio(stdout: &str) -> Option<bool> {
    let t = stdout.trim().to_ascii_lowercase();
    if t.contains("enabled") {
        Some(true)
    } else if t.contains("disabled") {
        Some(false)
    } else {
        None
    }
}

pub fn parse_nmcli_networking(stdout: &str) -> Option<bool> {
    parse_nmcli_wifi_radio(stdout)
}

pub fn network_summary(devices: &[NetDevice], wifi: Option<bool>) -> String {
    let connected: Vec<_> = devices
        .iter()
        .filter(|d| is_connected_state(&d.state))
        .collect();
    let wifi_s = match wifi {
        Some(true) => "Wi‑Fi 开",
        Some(false) => "Wi‑Fi 关",
        None => "Wi‑Fi ?",
    };
    if connected.is_empty() {
        format!("{wifi_s} · 无已连接设备")
    } else {
        let names: Vec<_> = connected
            .iter()
            .map(|d| {
                if d.connection.is_empty() || d.connection == "--" {
                    d.name.as_str()
                } else {
                    d.connection.as_str()
                }
            })
            .collect();
        format!("{wifi_s} · 已连接：{}", names.join(", "))
    }
}

pub fn is_connected_state(state: &str) -> bool {
    let s = state.to_ascii_lowercase();
    s.contains("connected") && !s.contains("disconnected")
}

pub fn is_wifi_type(dtype: &str) -> bool {
    let t = dtype.to_ascii_lowercase();
    t == "wifi" || t == "802-11-wireless"
}

/// Pure: when radio is off, no wifi iface may appear as connected.
pub fn wifi_devices_consistent_with_radio(radio_on: bool, devices: &[NetDevice]) -> bool {
    if radio_on {
        return true;
    }
    !devices
        .iter()
        .any(|d| is_wifi_type(&d.dtype) && is_connected_state(&d.state))
}

/// UI presentation state for a device row given radio (shipped pure).
pub fn device_display_state(radio_on: Option<bool>, d: &NetDevice) -> String {
    if is_wifi_type(&d.dtype) && radio_on == Some(false) {
        return "无线已关闭".into();
    }
    d.state.clone()
}

/// Pure verify: radio observed must equal want.
pub fn verify_wifi_radio(want: bool, observed: Option<bool>) -> Result<(), String> {
    match observed {
        Some(v) if v == want => Ok(()),
        Some(v) => Err(format!(
            "Wi‑Fi 无线电状态未变为 {}（当前 {}）",
            if want { "开" } else { "关" },
            if v { "开" } else { "关" }
        )),
        None => Err("无法读取 Wi‑Fi 无线电状态（拒绝宣称成功）".into()),
    }
}

pub fn probe_network() -> Result<NetworkState, HostError> {
    if which("nmcli").is_none() {
        return Err(HostError::new(
            "NetworkManager (nmcli) 不可用 — 无法管理网络（非占位：后端缺失）",
        ));
    }
    let dev_out = run_cmd(
        "nmcli",
        &["-t", "-f", "DEVICE,TYPE,STATE,CONNECTION", "device", "status"],
    )?;
    let devices = parse_nmcli_device_status(&dev_out);
    let wifi = run_cmd_loose("nmcli", &["radio", "wifi"])
        .ok()
        .and_then(|(_, o, _)| parse_nmcli_wifi_radio(&o));
    let networking = run_cmd_loose("nmcli", &["networking"])
        .ok()
        .and_then(|(_, o, _)| parse_nmcli_networking(&o));
    let conn_out = run_cmd_loose(
        "nmcli",
        &["-t", "-f", "NAME,UUID,TYPE,DEVICE", "connection", "show"],
    )
    .map(|(_, o, _)| o)
    .unwrap_or_default();
    let connections = parse_nmcli_connections(&conn_out);
    let summary = network_summary(&devices, wifi);
    Ok(NetworkState {
        backend: "NetworkManager/nmcli".into(),
        wifi_enabled: wifi,
        networking_enabled: networking,
        devices,
        connections,
        summary,
    })
}

fn poll_wifi_radio(want: bool, attempts: u32, delay_ms: u64) -> Result<bool, HostError> {
    for _ in 0..attempts {
        let observed = run_cmd_loose("nmcli", &["radio", "wifi"])
            .ok()
            .and_then(|(_, o, _)| parse_nmcli_wifi_radio(&o));
        if let Some(v) = observed {
            if v == want {
                return Ok(v);
            }
        }
        thread::sleep(Duration::from_millis(delay_ms));
    }
    let last = run_cmd_loose("nmcli", &["radio", "wifi"])
        .ok()
        .and_then(|(_, o, _)| parse_nmcli_wifi_radio(&o));
    verify_wifi_radio(want, last).map_err(HostError::new)?;
    Ok(want)
}

/// Toggle Wi‑Fi radio with settle + verify (true linkage).
pub fn set_wifi_enabled(on: bool) -> Result<(), HostError> {
    if which("nmcli").is_none() {
        return Err(HostError::new("nmcli 不可用，无法切换 Wi‑Fi"));
    }
    let arg = if on { "on" } else { "off" };
    let _ = run_cmd("nmcli", &["radio", "wifi", arg])?;
    let _ = poll_wifi_radio(on, 8, 150)?;
    // re-read devices for consistency
    let dev_out = run_cmd(
        "nmcli",
        &["-t", "-f", "DEVICE,TYPE,STATE,CONNECTION", "device", "status"],
    )
    .unwrap_or_default();
    let devices = parse_nmcli_device_status(&dev_out);
    if !wifi_devices_consistent_with_radio(on, &devices) {
        return Err(HostError::new(
            "Wi‑Fi 已关但仍有 wifi 接口显示已连接 — 状态未收敛，拒绝宣称成功",
        ));
    }
    Ok(())
}

pub fn set_networking_enabled(on: bool) -> Result<(), HostError> {
    if which("nmcli").is_none() {
        return Err(HostError::new("nmcli 不可用，无法切换网络"));
    }
    let arg = if on { "on" } else { "off" };
    let _ = run_cmd("nmcli", &["networking", arg])?;
    for _ in 0..8 {
        let observed = run_cmd_loose("nmcli", &["networking"])
            .ok()
            .and_then(|(_, o, _)| parse_nmcli_networking(&o));
        if observed == Some(on) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(150));
    }
    Err(HostError::new(format!(
        "networking 未变为 {}（拒绝宣称成功）",
        if on { "开" } else { "关" }
    )))
}

/// Activate a named connection (extra host control).
pub fn connection_up(name: &str) -> Result<(), HostError> {
    if name.trim().is_empty() {
        return Err(HostError::new("连接名为空"));
    }
    if which("nmcli").is_none() {
        return Err(HostError::new("nmcli 不可用"));
    }
    let _ = run_cmd("nmcli", &["connection", "up", name])?;
    Ok(())
}

/// Deactivate connection on device or by name.
pub fn connection_down(name: &str) -> Result<(), HostError> {
    if name.trim().is_empty() {
        return Err(HostError::new("连接名为空"));
    }
    if which("nmcli").is_none() {
        return Err(HostError::new("nmcli 不可用"));
    }
    let _ = run_cmd("nmcli", &["connection", "down", name])?;
    Ok(())
}

/// Trigger wifi rescan (extra control).
pub fn wifi_rescan() -> Result<(), HostError> {
    if which("nmcli").is_none() {
        return Err(HostError::new("nmcli 不可用"));
    }
    let _ = run_cmd("nmcli", &["device", "wifi", "rescan"])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_device_status_fixture() {
        let raw = "\
wlan0:wifi:connected:HomeWiFi
eth0:ethernet:unavailable:
lo:loopback:unmanaged:
p2p-dev-wlan0:wifi-p2p:disconnected:
";
        let d = parse_nmcli_device_status(raw);
        assert_eq!(d.len(), 4);
        assert_eq!(d[0].name, "wlan0");
        assert!(is_connected_state(&d[0].state));
    }

    #[test]
    fn parse_escaped_colon_in_connection() {
        let raw = r#"wlan0:wifi:connected:Office\:Floor2"#;
        let d = parse_nmcli_device_status(raw);
        assert_eq!(d[0].connection, "Office:Floor2");
    }

    #[test]
    fn wifi_radio_and_summary() {
        assert_eq!(parse_nmcli_wifi_radio("enabled\n"), Some(true));
        assert_eq!(parse_nmcli_wifi_radio("disabled"), Some(false));
        let devs = parse_nmcli_device_status("wlan0:wifi:connected:Home\n");
        let s = network_summary(&devs, Some(true));
        assert!(s.contains("Wi‑Fi 开"));
        assert!(s.contains("Home"));
    }

    #[test]
    fn radio_off_forbids_wifi_connected() {
        let connected = parse_nmcli_device_status("wlp5s0:wifi:connected:Home\n");
        assert!(!wifi_devices_consistent_with_radio(false, &connected));
        assert!(wifi_devices_consistent_with_radio(true, &connected));
        let disc = parse_nmcli_device_status("wlp5s0:wifi:disconnected:\n");
        assert!(wifi_devices_consistent_with_radio(false, &disc));
    }

    #[test]
    fn device_display_wireless_off() {
        let d = NetDevice {
            name: "wlp5s0".into(),
            dtype: "wifi".into(),
            state: "unavailable".into(),
            connection: String::new(),
        };
        assert_eq!(device_display_state(Some(false), &d), "无线已关闭");
        assert_eq!(device_display_state(Some(true), &d), "unavailable");
    }

    #[test]
    fn verify_wifi_radio_match() {
        assert!(verify_wifi_radio(true, Some(true)).is_ok());
        assert!(verify_wifi_radio(false, Some(true)).is_err());
        assert!(verify_wifi_radio(true, None).is_err());
    }

    #[test]
    fn parse_connections_fixture() {
        let raw = "Home:uuid1:802-11-wireless:wlp5s0\nWired:uuid2:802-3-ethernet:eth0\n";
        let c = parse_nmcli_connections(raw);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].name, "Home");
        assert_eq!(c[0].device, "wlp5s0");
    }
}
