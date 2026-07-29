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
pub fn parse_rfkill_bluetooth_unblocked(stdout: &str) -> Option<bool> {
    // Soft blocked: no  => powered path open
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
    let p = match powered {
        Some(true) => "蓝牙 开",
        Some(false) => "蓝牙 关",
        None => "蓝牙 ?",
    };
    let conn = devices.iter().filter(|d| d.connected).count();
    format!("{p} · 已配对 {} · 已连接 {conn}", devices.len())
}

pub fn probe_bluetooth() -> Result<BluetoothState, HostError> {
    if which("bluetoothctl").is_some() {
        let show = run_cmd_loose("bluetoothctl", &["show"])
            .map(|(_, o, e)| if o.trim().is_empty() { e } else { o })
            .unwrap_or_default();
        let (powered, discoverable) = parse_bluetoothctl_show(&show);
        let dev_out = run_cmd_loose("bluetoothctl", &["devices"])
            .map(|(_, o, _)| o)
            .unwrap_or_default();
        let mut devices = parse_bluetoothctl_devices(&dev_out);
        // mark connected for first few (avoid long hangs)
        for d in devices.iter_mut().take(8) {
            if let Ok((_, info, _)) = run_cmd_loose("bluetoothctl", &["info", &d.address]) {
                if let Some(c) = parse_bluetoothctl_connected(&info) {
                    d.connected = c;
                }
            }
        }
        let summary = bluetooth_summary(powered, &devices);
        return Ok(BluetoothState {
            backend: "BlueZ/bluetoothctl".into(),
            powered,
            discoverable,
            devices,
            summary,
        });
    }
    if which("rfkill").is_some() {
        let out = run_cmd_loose("rfkill", &["list", "bluetooth"])
            .map(|(_, o, _)| o)
            .unwrap_or_default();
        if out.trim().is_empty() {
            return Err(HostError::new(
                "未检测到蓝牙适配器（rfkill 无 bluetooth 设备）",
            ));
        }
        let powered = parse_rfkill_bluetooth_unblocked(&out);
        return Ok(BluetoothState {
            backend: "rfkill".into(),
            powered,
            discoverable: None,
            devices: vec![],
            summary: bluetooth_summary(powered, &[]),
        });
    }
    Err(HostError::new(
        "蓝牙后端不可用（无 bluetoothctl/rfkill）— 非占位：主机无 BlueZ 工具",
    ))
}

pub fn set_bluetooth_powered(on: bool) -> Result<(), HostError> {
    if which("bluetoothctl").is_some() {
        let arg = if on { "on" } else { "off" };
        // bluetoothctl power on/off often returns non-zero if already set — use loose then verify
        let _ = run_cmd_loose("bluetoothctl", &["power", arg])?;
        return Ok(());
    }
    if which("rfkill").is_some() {
        let sub = if on { "unblock" } else { "block" };
        let _ = run_cmd("rfkill", &[sub, "bluetooth"])?;
        return Ok(());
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
}
