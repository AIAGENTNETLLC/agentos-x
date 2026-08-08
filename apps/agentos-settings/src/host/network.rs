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
    let en = crate::i18n::ui_lang() == crate::i18n::UiLang::En;
    let wifi_s = match (en, wifi) {
        (false, Some(true)) => "Wi‑Fi 开",
        (false, Some(false)) => "Wi‑Fi 关",
        (false, None) => "Wi‑Fi ?",
        (true, Some(true)) => "Wi‑Fi on",
        (true, Some(false)) => "Wi‑Fi off",
        (true, None) => "Wi‑Fi ?",
    };
    if connected.is_empty() {
        if en {
            format!("{wifi_s} · No devices connected")
        } else {
            format!("{wifi_s} · 无已连接设备")
        }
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
        if en {
            format!("{wifi_s} · Connected: {}", names.join(", "))
        } else {
            format!("{wifi_s} · 已连接：{}", names.join(", "))
        }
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

/// Product device list: hide loopback / p2p noise that crowded out nearby Wi‑Fi.
pub fn is_product_network_device(d: &NetDevice) -> bool {
    let name = d.name.to_ascii_lowercase();
    let dtype = d.dtype.to_ascii_lowercase();
    if name == "lo" || name.starts_with("lo:") {
        return false;
    }
    if name.starts_with("p2p-") || dtype.contains("p2p") {
        return false;
    }
    if dtype.contains("loopback") {
        return false;
    }
    true
}

/// NM soft-kill when radio is off (typical `unavailable`, not hardware dead).
pub fn is_wifi_radio_unusable_state(state: &str) -> bool {
    state.to_ascii_lowercase().contains("unavailable")
}

/// M2 P4-a: 头部短状态（长 summary 移副题行，不再塞 pill 互压）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetShort {
    /// 网络总开关关闭
    Disabled,
    /// 任一产品设备已连接
    Online,
    /// 开但无连接
    Offline,
}

pub fn net_short_status(st: &NetworkState) -> NetShort {
    if st.networking_enabled == Some(false) {
        return NetShort::Disabled;
    }
    // Use raw NM state — not localized display labels (labels follow UI language).
    let online = st
        .devices
        .iter()
        .filter(|d| is_product_network_device(d))
        .any(|d| {
            if is_wifi_type(&d.dtype) && st.wifi_enabled == Some(false) {
                return false;
            }
            is_connected_state(&d.state)
        });
    if online {
        NetShort::Online
    } else {
        NetShort::Offline
    }
}

/// M2: nmcli 信号强度 0-100 → 信号格 0-4（SignalBars 图标填充档）。
pub fn signal_level(signal: &str) -> u8 {
    let v: u32 = signal.trim().parse().unwrap_or(0);
    match v {
        80..=100 => 4,
        60..=79 => 3,
        40..=59 => 2,
        1..=39 => 1,
        _ => 0,
    }
}

/// Pure bidirectional device ⇔ radio consistency (true linkage gate).
/// - radio off: no wifi iface may appear connected
/// - radio on: no wifi iface may remain in radio-off unusable (`unavailable`)
pub fn wifi_devices_consistent_with_radio(radio_on: bool, devices: &[NetDevice]) -> bool {
    if radio_on {
        !devices
            .iter()
            .any(|d| is_wifi_type(&d.dtype) && is_wifi_radio_unusable_state(&d.state))
    } else {
        !devices
            .iter()
            .any(|d| is_wifi_type(&d.dtype) && is_connected_state(&d.state))
    }
}

/// UI presentation state for a device row given radio (follows session UI language).
pub fn device_display_state(radio_on: Option<bool>, d: &NetDevice) -> String {
    let en = crate::i18n::ui_lang() == crate::i18n::UiLang::En;
    if is_wifi_type(&d.dtype) && radio_on == Some(false) {
        return if en {
            "Wi‑Fi off".into()
        } else {
            "无线已关闭".into()
        };
    }
    let st = d.state.to_ascii_lowercase();
    if is_wifi_type(&d.dtype) && is_wifi_radio_unusable_state(&d.state) {
        return if en {
            "Interface not ready (cannot scan)".into()
        } else {
            "接口未就绪（无法扫描）".into()
        };
    }
    if st.contains("connected") && !st.contains("disconnected") {
        return if en {
            "Connected".into()
        } else {
            "已连接".into()
        };
    }
    if st.contains("connecting") {
        return if en {
            "Connecting".into()
        } else {
            "连接中".into()
        };
    }
    if st.contains("disconnected") {
        return if en {
            "Disconnected".into()
        } else {
            "未连接".into()
        };
    }
    if st.contains("unmanaged") {
        return if en {
            "Unmanaged".into()
        } else {
            "未托管".into()
        };
    }
    if st.contains("unavailable") {
        return if en {
            "Unavailable".into()
        } else {
            "不可用".into()
        };
    }
    d.state.clone()
}

/// Pure verify: radio observed must equal want.
pub fn verify_wifi_radio(want: bool, observed: Option<bool>) -> Result<(), String> {
    let en = crate::i18n::ui_lang() == crate::i18n::UiLang::En;
    match observed {
        Some(v) if v == want => Ok(()),
        Some(v) => {
            let want_s = if want {
                if en {
                    "on"
                } else {
                    "开"
                }
            } else if en {
                "off"
            } else {
                "关"
            };
            let got_s = if v {
                if en {
                    "on"
                } else {
                    "开"
                }
            } else if en {
                "off"
            } else {
                "关"
            };
            Err(if en {
                format!("Wi‑Fi radio did not become {want_s} (now {got_s})")
            } else {
                format!("Wi‑Fi 无线电状态未变为 {want_s}（当前 {got_s}）")
            })
        }
        None => Err(if en {
            "Cannot read Wi‑Fi radio state (refusing success)".into()
        } else {
            "无法读取 Wi‑Fi 无线电状态（拒绝宣称成功）".into()
        }),
    }
}

pub fn probe_network() -> Result<NetworkState, HostError> {
    if which("nmcli").is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "NetworkManager (nmcli) 不可用 — 无法管理网络（非占位：后端缺失）",
            "NetworkManager (nmcli) unavailable — cannot manage network (not a stub: backend missing)",
        )));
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

fn poll_wifi_devices_consistent(on: bool, attempts: u32, delay_ms: u64) -> Result<(), HostError> {
    let mut last_devices: Vec<NetDevice> = Vec::new();
    let mut saw_status = false;
    for _ in 0..attempts {
        match run_cmd(
            "nmcli",
            &["-t", "-f", "DEVICE,TYPE,STATE,CONNECTION", "device", "status"],
        ) {
            Ok(dev_out) => {
                saw_status = true;
                last_devices = parse_nmcli_device_status(&dev_out);
                if wifi_devices_consistent_with_radio(on, &last_devices) {
                    return Ok(());
                }
            }
            Err(_) => {
                // keep trying; final failure handled below
            }
        }
        thread::sleep(Duration::from_millis(delay_ms));
    }
    if !saw_status {
        return Err(HostError::new(
            "无法读取网络设备状态（拒绝宣称 Wi‑Fi 切换成功）",
        ));
    }
    if wifi_devices_consistent_with_radio(on, &last_devices) {
        return Ok(());
    }
    let msg = if on {
        "Wi‑Fi 已开但 wifi 接口仍为 unavailable — 状态未收敛，拒绝宣称成功"
    } else {
        "Wi‑Fi 已关但仍有 wifi 接口显示已连接 — 状态未收敛，拒绝宣称成功"
    };
    Err(HostError::new(msg))
}

/// Toggle Wi‑Fi radio with settle + verify (true linkage).
/// Success only if radio matches intent **and** wifi device rows match radio rules.
/// iwlwifi can sit in `unavailable` ~0.3–2s after radio-on; poll long enough.
pub fn set_wifi_enabled(on: bool) -> Result<(), HostError> {
    if which("nmcli").is_none() {
        return Err(HostError::new("nmcli 不可用，无法切换 Wi‑Fi"));
    }
    let arg = if on { "on" } else { "off" };
    let _ = run_cmd("nmcli", &["radio", "wifi", arg])?;
    let _ = poll_wifi_radio(on, 12, 200)?;
    // Radio on: wait for iface to leave soft-kill `unavailable` (scan prerequisite).
    poll_wifi_devices_consistent(on, 25, 200)?;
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

/// Pure: connection is active when DEVICE is non-empty and not `--`.
pub fn connection_is_active(conns: &[NetConnection], name: &str) -> bool {
    conns.iter().any(|c| {
        c.name == name && !c.device.is_empty() && c.device != "--"
    })
}

/// Pure verify for connection up/down intent.
pub fn verify_connection_active(
    name: &str,
    want_active: bool,
    conns: &[NetConnection],
) -> Result<(), String> {
    let active = connection_is_active(conns, name);
    if active == want_active {
        Ok(())
    } else if want_active {
        Err(format!("连接「{name}」未激活（设备未绑定）"))
    } else {
        Err(format!("连接「{name}」仍处于激活状态"))
    }
}

fn read_connections() -> Result<Vec<NetConnection>, HostError> {
    let conn_out = run_cmd(
        "nmcli",
        &["-t", "-f", "NAME,UUID,TYPE,DEVICE", "connection", "show"],
    )?;
    Ok(parse_nmcli_connections(&conn_out))
}

fn poll_connection_active(
    name: &str,
    want_active: bool,
    attempts: u32,
    delay_ms: u64,
) -> Result<(), HostError> {
    let mut last: Vec<NetConnection> = Vec::new();
    let mut saw = false;
    for _ in 0..attempts {
        match read_connections() {
            Ok(c) => {
                saw = true;
                last = c;
                if verify_connection_active(name, want_active, &last).is_ok() {
                    return Ok(());
                }
            }
            Err(_) => {}
        }
        thread::sleep(Duration::from_millis(delay_ms));
    }
    if !saw {
        return Err(HostError::new("无法读取连接列表（拒绝宣称连接状态已变）"));
    }
    verify_connection_active(name, want_active, &last).map_err(HostError::new)
}

/// Activate a named connection with settle + verify (true linkage).
pub fn connection_up(name: &str) -> Result<(), HostError> {
    if name.trim().is_empty() {
        return Err(HostError::new("连接名为空"));
    }
    if which("nmcli").is_none() {
        return Err(HostError::new("nmcli 不可用"));
    }
    let _ = run_cmd("nmcli", &["connection", "up", name])?;
    poll_connection_active(name, true, 12, 200)?;
    Ok(())
}

/// Deactivate connection by name with settle + verify.
pub fn connection_down(name: &str) -> Result<(), HostError> {
    if name.trim().is_empty() {
        return Err(HostError::new("连接名为空"));
    }
    if which("nmcli").is_none() {
        return Err(HostError::new("nmcli 不可用"));
    }
    let _ = run_cmd("nmcli", &["connection", "down", name])?;
    poll_connection_active(name, false, 12, 200)?;
    Ok(())
}

/// Trigger wifi rescan with preflight (device must be scannable) + settle.
///
/// Product path: if radio is soft-off or iface is still `unavailable`, turn radio
/// on and wait for scannable state — do not leave the user with "Scanning not
/// allowed while unavailable" as a dead end after they hit 扫描.
pub fn wifi_rescan() -> Result<(), HostError> {
    if which("nmcli").is_none() {
        return Err(HostError::new("nmcli 不可用"));
    }
    let st = probe_network()?;
    let radio_off = st.wifi_enabled == Some(false);
    let wifi_stuck = st.devices.iter().any(|d| {
        is_wifi_type(&d.dtype) && is_wifi_radio_unusable_state(&d.state)
    });
    if radio_off || wifi_stuck {
        // Soft-kill recovery: open radio and wait for iface to leave unavailable.
        set_wifi_enabled(true).map_err(|e| {
            HostError::new(format!(
                "扫描前无法打开 Wi‑Fi：{}（请确认 wpa_supplicant / 射频权限）",
                e.message
            ))
        })?;
    }
    match run_cmd("nmcli", &["device", "wifi", "rescan"]) {
        Ok(_) => {}
        Err(e) => {
            let m = e.message.to_ascii_lowercase();
            if m.contains("unavailable") || m.contains("not allowed") {
                // One more recovery pass: radio may have flapped.
                let _ = set_wifi_enabled(true);
                if let Err(e2) = run_cmd("nmcli", &["device", "wifi", "rescan"]) {
                    return Err(HostError::new(format!(
                        "扫描被拒绝：无线接口仍不可用（{}）。已尝试打开射频仍失败",
                        e2.message
                    )));
                }
            } else if m.contains("not authorized") || m.contains("authorization") {
                return Err(HostError::new(
                    "无权限扫描 Wi‑Fi（polkit / netdev）。请确认当前用户可管理网络",
                ));
            } else {
                return Err(e);
            }
        }
    }
    // Settle so list refresh sees new BSS
    thread::sleep(Duration::from_millis(600));
    Ok(())
}

/// Visible Wi‑Fi access point (from `nmcli device wifi list`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiAccessPoint {
    pub ssid: String,
    pub signal: String,
    pub security: String,
    pub in_use: bool,
}

/// Parse `nmcli -t -f SSID,SIGNAL,SECURITY,IN-USE device wifi list` (shipped).
pub fn parse_wifi_list(stdout: &str) -> Vec<WifiAccessPoint> {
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
        let ssid = parts[0].clone();
        if ssid.is_empty() {
            continue;
        }
        let signal = parts.get(1).cloned().unwrap_or_default();
        let security = parts.get(2).cloned().unwrap_or_default();
        let in_use = parts
            .get(3)
            .map(|s| s.trim() == "*" || s.eq_ignore_ascii_case("yes"))
            .unwrap_or(false);
        out.push(WifiAccessPoint {
            ssid,
            signal,
            security,
            in_use,
        });
    }
    out
}

/// Probe nearby / known wifi list (host-backed row data).
pub fn probe_wifi_list() -> Result<Vec<WifiAccessPoint>, HostError> {
    if which("nmcli").is_none() {
        return Err(HostError::new("nmcli 不可用"));
    }
    let out = run_cmd(
        "nmcli",
        &["-t", "-f", "SSID,SIGNAL,SECURITY,IN-USE", "device", "wifi", "list"],
    )?;
    Ok(parse_wifi_list(&out))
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
        crate::i18n::set_ui_lang(crate::i18n::UiLang::Zh);
        let s = network_summary(&devs, Some(true));
        assert!(s.contains("Wi‑Fi 开"));
        assert!(s.contains("Home"));
        crate::i18n::set_ui_lang(crate::i18n::UiLang::En);
        let s_en = network_summary(&devs, Some(true));
        assert!(s_en.contains("Wi‑Fi on"));
        assert!(s_en.contains("Home"));
        assert!(!s_en.contains("开"));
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
    fn radio_on_forbids_wifi_unavailable() {
        // User example: Wi‑Fi switch ON but wlp5s0 still unavailable → NOT consistent.
        let stuck = parse_nmcli_device_status("wlp5s0:wifi:unavailable:\n");
        assert!(!wifi_devices_consistent_with_radio(true, &stuck));
        let disc = parse_nmcli_device_status("wlp5s0:wifi:disconnected:\n");
        assert!(wifi_devices_consistent_with_radio(true, &disc));
        let conn = parse_nmcli_device_status("wlp5s0:wifi:connected:Home\n");
        assert!(wifi_devices_consistent_with_radio(true, &conn));
        // no wifi devices → OK (no soft-kill rows to clear)
        assert!(wifi_devices_consistent_with_radio(true, &[]));
        assert!(is_wifi_radio_unusable_state("unavailable"));
        assert!(!is_wifi_radio_unusable_state("disconnected"));
    }

    #[test]
    fn device_display_wireless_off() {
        let d = NetDevice {
            name: "wlp5s0".into(),
            dtype: "wifi".into(),
            state: "unavailable".into(),
            connection: String::new(),
        };
        crate::i18n::set_ui_lang(crate::i18n::UiLang::Zh);
        assert_eq!(device_display_state(Some(false), &d), "无线已关闭");
        // radio on + unavailable → product label, not raw NM English
        assert!(device_display_state(Some(true), &d).contains("未就绪"));
        crate::i18n::set_ui_lang(crate::i18n::UiLang::En);
        assert_eq!(device_display_state(Some(false), &d), "Wi‑Fi off");
        assert!(device_display_state(Some(true), &d).contains("not ready")
            || device_display_state(Some(true), &d).contains("Interface"));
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

    #[test]
    fn connection_active_verify_match() {
        let c = parse_nmcli_connections(
            "Home:uuid1:802-11-wireless:wlp5s0\nOffice:uuid2:802-11-wireless:--\n",
        );
        assert!(connection_is_active(&c, "Home"));
        assert!(!connection_is_active(&c, "Office"));
        assert!(verify_connection_active("Home", true, &c).is_ok());
        assert!(verify_connection_active("Home", false, &c).is_err());
        assert!(verify_connection_active("Office", false, &c).is_ok());
        assert!(verify_connection_active("Office", true, &c).is_err());
        assert!(verify_connection_active("Missing", true, &c).is_err());
    }

    #[test]
    fn parse_wifi_list_fixture() {
        let raw = "\
HomeNet:80:WPA2:*
Cafe:40:WPA2:
Hidden\\:SSID:10:WEP:
";
        let aps = parse_wifi_list(raw);
        assert_eq!(aps.len(), 3);
        assert_eq!(aps[0].ssid, "HomeNet");
        assert!(aps[0].in_use);
        assert_eq!(aps[1].signal, "40");
        assert!(!aps[1].in_use);
        assert_eq!(aps[2].ssid, "Hidden:SSID");
    }

    #[test]
    fn product_devices_hide_lo_and_p2p() {
        let raw = "\
wlan0:wifi:disconnected:
eth0:ethernet:connected:Wired
lo:loopback:unmanaged:
p2p-dev-wlan0:wifi-p2p:disconnected:
";
        let d = parse_nmcli_device_status(raw);
        let vis: Vec<_> = d.iter().filter(|x| is_product_network_device(x)).collect();
        assert_eq!(vis.len(), 2);
        assert_eq!(vis[0].name, "wlan0");
        assert_eq!(vis[1].name, "eth0");
    }

    #[test]
    fn net_short_status_covers_three_states() {
        let mk = |net: Option<bool>, wifi: Option<bool>, devs: &str| NetworkState {
            backend: "nm".into(),
            wifi_enabled: wifi,
            networking_enabled: net,
            devices: parse_nmcli_device_status(devs),
            connections: Vec::new(),
            summary: String::new(),
        };
        // 总开关关闭 → Disabled（即使有设备连着）
        let st = mk(Some(false), Some(true), "eth0:ethernet:connected:Wired\n");
        assert_eq!(net_short_status(&st), NetShort::Disabled);
        // 有产品设备已连接 → Online；lo/p2p 不算
        let st = mk(
            Some(true),
            Some(true),
            "eth0:ethernet:connected:Wired\nlo:loopback:unmanaged:\n",
        );
        assert_eq!(net_short_status(&st), NetShort::Online);
        let st = mk(Some(true), Some(true), "lo:loopback:unmanaged:\n");
        assert_eq!(net_short_status(&st), NetShort::Offline);
        // wifi 关闭 + 有线断开 → Offline
        let st = mk(
            Some(true),
            Some(false),
            "wlp5s0:wifi:unavailable:\neth0:ethernet:disconnected:\n",
        );
        assert_eq!(net_short_status(&st), NetShort::Offline);
    }

    #[test]
    fn signal_level_buckets() {
        assert_eq!(signal_level("100"), 4);
        assert_eq!(signal_level("80"), 4);
        assert_eq!(signal_level("79"), 3);
        assert_eq!(signal_level("40"), 2);
        assert_eq!(signal_level("1"), 1);
        assert_eq!(signal_level("0"), 0);
        assert_eq!(signal_level(""), 0);
        assert_eq!(signal_level("abc"), 0);
    }
}
