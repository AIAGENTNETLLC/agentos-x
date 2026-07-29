//! Network panel — NetworkManager via nmcli (shipped).

use super::common::{run_cmd, run_cmd_loose, which, HostError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetDevice {
    pub name: String,
    pub dtype: String,
    pub state: String,
    pub connection: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkState {
    pub backend: String,
    pub wifi_enabled: Option<bool>,
    pub networking_enabled: Option<bool>,
    pub devices: Vec<NetDevice>,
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
        // fields may contain escaped \:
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

/// Parse `nmcli radio wifi` → enabled/disabled (shipped).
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

/// Parse `nmcli networking` (shipped).
pub fn parse_nmcli_networking(stdout: &str) -> Option<bool> {
    parse_nmcli_wifi_radio(stdout)
}

/// Build summary line from devices (shipped pure).
pub fn network_summary(devices: &[NetDevice], wifi: Option<bool>) -> String {
    let connected: Vec<_> = devices
        .iter()
        .filter(|d| d.state.contains("connected") && !d.state.contains("disconnected"))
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

/// Live probe NetworkManager (shipped entry).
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
    let summary = network_summary(&devices, wifi);
    Ok(NetworkState {
        backend: "NetworkManager/nmcli".into(),
        wifi_enabled: wifi,
        networking_enabled: networking,
        devices,
        summary,
    })
}

/// Toggle Wi‑Fi radio (real control).
pub fn set_wifi_enabled(on: bool) -> Result<(), HostError> {
    if which("nmcli").is_none() {
        return Err(HostError::new("nmcli 不可用，无法切换 Wi‑Fi"));
    }
    let arg = if on { "on" } else { "off" };
    let _ = run_cmd("nmcli", &["radio", "wifi", arg])?;
    Ok(())
}

/// Toggle networking master switch.
pub fn set_networking_enabled(on: bool) -> Result<(), HostError> {
    if which("nmcli").is_none() {
        return Err(HostError::new("nmcli 不可用，无法切换网络"));
    }
    let arg = if on { "on" } else { "off" };
    let _ = run_cmd("nmcli", &["networking", arg])?;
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
        assert_eq!(d[0].dtype, "wifi");
        assert!(d[0].state.contains("connected"));
        assert_eq!(d[0].connection, "HomeWiFi");
        assert_eq!(d[1].dtype, "ethernet");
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
}
