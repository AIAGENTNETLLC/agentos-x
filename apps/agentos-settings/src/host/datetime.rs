//! Date & time — timedatectl (shipped).

use super::common::{run_cmd, which, HostError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateTimeState {
    pub backend: String,
    pub local_time: String,
    pub universal_time: String,
    pub rtc_time: String,
    pub time_zone: String,
    pub ntp: Option<bool>,
    pub summary: String,
}

/// Parse `timedatectl status` (or plain timedatectl) key lines (shipped).
pub fn parse_timedatectl_status(stdout: &str) -> DateTimeState {
    let mut local_time = String::new();
    let mut universal_time = String::new();
    let mut rtc_time = String::new();
    let mut time_zone = String::new();
    let mut ntp = None;
    for line in stdout.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Local time:") {
            local_time = rest.trim().to_string();
        } else if let Some(rest) = t.strip_prefix("Universal time:") {
            universal_time = rest.trim().to_string();
        } else if let Some(rest) = t.strip_prefix("RTC time:") {
            rtc_time = rest.trim().to_string();
        } else if let Some(rest) = t.strip_prefix("Time zone:") {
            // Asia/Shanghai (CST, +0800)
            time_zone = rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_string();
        } else if let Some(rest) = t.strip_prefix("System clock synchronized:") {
            // yes/no related to NTP success
            let _ = rest;
        } else if let Some(rest) = t.strip_prefix("NTP service:") {
            let v = rest.trim().to_ascii_lowercase();
            ntp = Some(v.contains("active"));
        } else if let Some(rest) = t.strip_prefix("Network time on:") {
            // older timedatectl
            ntp = Some(rest.trim().eq_ignore_ascii_case("yes"));
        } else if let Some(rest) = t.strip_prefix("NTP enabled:") {
            ntp = Some(rest.trim().eq_ignore_ascii_case("yes"));
        }
    }
    let summary = datetime_summary(&time_zone, ntp, &local_time);
    DateTimeState {
        backend: "timedatectl".into(),
        local_time,
        universal_time,
        rtc_time,
        time_zone,
        ntp,
        summary,
    }
}

pub fn datetime_summary(tz: &str, ntp: Option<bool>, local: &str) -> String {
    let n = match ntp {
        Some(true) => "NTP 开",
        Some(false) => "NTP 关",
        None => "NTP ?",
    };
    let tz = if tz.is_empty() { "?" } else { tz };
    if local.is_empty() {
        format!("{tz} · {n}")
    } else {
        format!("{tz} · {n} · {local}")
    }
}

pub fn probe_datetime() -> Result<DateTimeState, HostError> {
    if which("timedatectl").is_none() {
        // Fallback: local clock via date command
        if which("date").is_some() {
            let local = run_cmd("date", &[]).unwrap_or_default();
            return Ok(DateTimeState {
                backend: "date".into(),
                local_time: local.trim().to_string(),
                universal_time: String::new(),
                rtc_time: String::new(),
                time_zone: std::env::var("TZ").unwrap_or_default(),
                ntp: None,
                summary: datetime_summary(
                    &std::env::var("TZ").unwrap_or_else(|_| "?".into()),
                    None,
                    local.trim(),
                ),
            });
        }
        return Err(HostError::new(
            "日期时间后端不可用（无 timedatectl/date）",
        ));
    }
    let out = run_cmd("timedatectl", &["status"]).or_else(|_| run_cmd("timedatectl", &[]))?;
    let mut st = parse_timedatectl_status(&out);
    st.backend = "timedatectl".into();
    Ok(st)
}

pub fn set_ntp(enabled: bool) -> Result<(), HostError> {
    if which("timedatectl").is_none() {
        return Err(HostError::new("timedatectl 不可用，无法切换 NTP"));
    }
    let arg = if enabled { "true" } else { "false" };
    let _ = run_cmd("timedatectl", &["set-ntp", arg])?;
    Ok(())
}

pub fn set_timezone(tz: &str) -> Result<(), HostError> {
    if which("timedatectl").is_none() {
        return Err(HostError::new("timedatectl 不可用，无法设置时区"));
    }
    if tz.is_empty() || tz.contains(' ') {
        return Err(HostError::new("非法时区名"));
    }
    let _ = run_cmd("timedatectl", &["set-timezone", tz])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_timedatectl_fixture() {
        let raw = "\
               Local time: Wed 2026-07-30 16:40:00 CST
           Universal time: Wed 2026-07-30 08:40:00 UTC
                 RTC time: Wed 2026-07-30 08:40:00
                Time zone: Asia/Shanghai (CST, +0800)
System clock synchronized: yes
              NTP service: active
          RTC in local TZ: no
";
        let st = parse_timedatectl_status(raw);
        assert_eq!(st.time_zone, "Asia/Shanghai");
        assert_eq!(st.ntp, Some(true));
        assert!(st.local_time.contains("2026"));
        assert!(st.summary.contains("Asia/Shanghai"));
        assert!(st.summary.contains("NTP 开"));
    }
}
