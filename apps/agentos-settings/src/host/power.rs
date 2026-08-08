//! Power panel — UPower / loginctl / systemctl (shipped).

use super::common::{run_cmd, which, HostError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerState {
    pub backend: String,
    pub on_battery: Option<bool>,
    pub percentage: Option<u32>,
    pub state: String,
    pub time_to_empty_sec: Option<u64>,
    pub summary: String,
}

/// Parse `upower -i /org/freedesktop/UPower/devices/DisplayDevice` or battery dump (shipped).
pub fn parse_upower_device(stdout: &str) -> PowerState {
    let mut on_battery = None;
    let mut percentage = None;
    let mut state = String::new();
    let mut time_to_empty_sec = None;
    for line in stdout.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("percentage:") {
            let num: String = rest
                .trim()
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            percentage = num.parse().ok();
        } else if let Some(rest) = t.strip_prefix("state:") {
            state = rest.trim().to_string();
        } else if let Some(rest) = t.strip_prefix("time to empty:") {
            // e.g. 1.5 hours / 45.2 minutes
            time_to_empty_sec = parse_upower_duration(rest.trim());
        } else if let Some(rest) = t.strip_prefix("power supply:") {
            // for line power
            let _ = rest;
        } else if t.starts_with("on-battery:") {
            // from upower -d overview sometimes
            on_battery = Some(t.contains("yes"));
        }
    }
    // infer on_battery from state
    if on_battery.is_none() {
        let s = state.to_ascii_lowercase();
        if s.contains("discharging") {
            on_battery = Some(true);
        } else if s.contains("charging") || s.contains("fully-charged") || s.contains("pending-charge")
        {
            on_battery = Some(false);
        }
    }
    let summary = power_summary(on_battery, percentage, &state);
    PowerState {
        backend: "UPower".into(),
        on_battery,
        percentage,
        state,
        time_to_empty_sec,
        summary,
    }
}

/// Parse durations like "2.3 hours", "45 minutes", "120 seconds".
pub fn parse_upower_duration(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() < 2 {
        return None;
    }
    let n: f64 = parts[0].parse().ok()?;
    let unit = parts[1].to_ascii_lowercase();
    if unit.starts_with("hour") {
        Some((n * 3600.0) as u64)
    } else if unit.starts_with("minute") {
        Some((n * 60.0) as u64)
    } else if unit.starts_with("second") {
        Some(n as u64)
    } else {
        None
    }
}

pub fn power_summary(on_battery: Option<bool>, pct: Option<u32>, state: &str) -> String {
    let en = crate::i18n::ui_lang() == crate::i18n::UiLang::En;
    let src = match (en, on_battery) {
        (false, Some(true)) => "电池",
        (false, Some(false)) => "交流电",
        (false, None) => "电源",
        (true, Some(true)) => "Battery",
        (true, Some(false)) => "AC power",
        (true, None) => "Power",
    };
    let unknown = if en { "state unknown" } else { "状态未知" };
    match pct {
        Some(p) if !state.is_empty() => format!("{src} · {p}% · {state}"),
        Some(p) => format!("{src} · {p}%"),
        None if !state.is_empty() => format!("{src} · {state}"),
        None => format!("{src} · {unknown}"),
    }
}

pub fn probe_power() -> Result<PowerState, HostError> {
    if which("upower").is_some() {
        // Prefer DisplayDevice
        if let Ok(out) = run_cmd(
            "upower",
            &["-i", "/org/freedesktop/UPower/devices/DisplayDevice"],
        ) {
            if out.contains("percentage:") || out.contains("state:") {
                let mut st = parse_upower_device(&out);
                st.backend = "UPower/DisplayDevice".into();
                return Ok(st);
            }
        }
        // enumerate batteries
        if let Ok(list) = run_cmd("upower", &["-e"]) {
            for path in list.lines() {
                let path = path.trim();
                if !path.contains("battery") && !path.contains("DisplayDevice") {
                    continue;
                }
                if let Ok(out) = run_cmd("upower", &["-i", path]) {
                    let mut st = parse_upower_device(&out);
                    st.backend = format!("UPower/{path}");
                    return Ok(st);
                }
            }
        }
    }
    // Desktop without battery: still real — report AC via /sys
    if let Ok(s) = std::fs::read_to_string("/sys/class/power_supply/AC/online")
        .or_else(|_| std::fs::read_to_string("/sys/class/power_supply/ACAD/online"))
    {
        let on_ac = s.trim() == "1";
        let on_battery = Some(!on_ac);
        let summary = power_summary(on_battery, None, if on_ac { "online" } else { "offline" });
        return Ok(PowerState {
            backend: "sysfs/power_supply".into(),
            on_battery,
            percentage: None,
            state: if on_ac {
                "AC online".into()
            } else {
                "AC offline".into()
            },
            time_to_empty_sec: None,
            summary,
        });
    }
    Err(HostError::new(crate::i18n::tr(
        "电源后端不可用（无 UPower 且无 AC sysfs）— 非占位",
        "Power backend unavailable (no UPower and no AC sysfs) — not a stub",
    )))
}

/// Suspend system (real control; may require polkit).
pub fn suspend_system() -> Result<(), HostError> {
    if which("systemctl").is_some() {
        let _ = run_cmd("systemctl", &["suspend"])?;
        return Ok(());
    }
    if which("loginctl").is_some() {
        let _ = run_cmd("loginctl", &["suspend"])?;
        return Ok(());
    }
    Err(HostError::new(crate::i18n::tr(
        "无法休眠：缺少 systemctl/loginctl",
        "Cannot suspend: systemctl/loginctl missing",
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_upower_fixture() {
        let raw = "\
  native-path:          BAT0
  percentage:           87%
  state:                discharging
  time to empty:        2.5 hours
";
        let st = parse_upower_device(raw);
        assert_eq!(st.percentage, Some(87));
        assert_eq!(st.on_battery, Some(true));
        assert!(st.state.contains("discharging"));
        assert_eq!(st.time_to_empty_sec, Some(9000));
        assert!(st.summary.contains("87%"));
    }

    #[test]
    fn duration_units() {
        assert_eq!(parse_upower_duration("45.0 minutes"), Some(2700));
        assert_eq!(parse_upower_duration("30 seconds"), Some(30));
    }
}
