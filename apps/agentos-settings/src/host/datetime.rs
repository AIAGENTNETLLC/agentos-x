//! Date & time — timedatectl (shipped).
//! True linkage: set → settle → verify observed == want.

use super::common::{run_cmd, which, HostError};
use std::thread;
use std::time::Duration;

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

/// Parse `NTP service:` field value from timedatectl (shipped pure).
///
/// **Critical:** must not use bare `contains("active")` — the word **inactive**
/// also contains the substring `active` and would false-positive as ON.
pub fn parse_ntp_service_field(rest: &str) -> Option<bool> {
    let v = rest.trim().to_ascii_lowercase();
    if v.is_empty() {
        return None;
    }
    // First token only (timedatectl prints e.g. "active" / "inactive")
    let token = v.split_whitespace().next().unwrap_or("");
    match token {
        "active" | "yes" | "enabled" | "on" => Some(true),
        "inactive" | "n/a" | "na" | "no" | "disabled" | "failed" | "off" => Some(false),
        _ if token.starts_with("inactive") => Some(false),
        _ if token.starts_with("failed") => Some(false),
        _ if token.starts_with("active") => Some(true),
        _ => None,
    }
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
            // yes/no related to NTP success (not the enable switch)
            let _ = rest;
        } else if let Some(rest) = t.strip_prefix("NTP service:") {
            ntp = parse_ntp_service_field(rest);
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
    let en = crate::i18n::ui_lang() == crate::i18n::UiLang::En;
    let n = match (en, ntp) {
        (_, Some(true)) => if en { "Auto sync on" } else { "自动对时 开" },
        (_, Some(false)) => if en { "Auto sync off" } else { "自动对时 关" },
        _ => if en { "Auto sync ?" } else { "自动对时 ?" },
    };
    let tz_label = if tz.is_empty() {
        "?".to_string()
    } else {
        timezone_display_name(tz)
    };
    if local.is_empty() {
        format!("{tz_label} · {n}")
    } else {
        format!("{tz_label} · {n}")
    }
}

/// Product label for IANA timezone id (follows UI language).
pub fn timezone_display_name(tz: &str) -> String {
    let en = crate::i18n::ui_lang() == crate::i18n::UiLang::En;
    match (en, tz.trim()) {
        (false, "Asia/Shanghai" | "Asia/Chongqing" | "Asia/Urumqi") => "中国（上海）".into(),
        (true, "Asia/Shanghai" | "Asia/Chongqing" | "Asia/Urumqi") => "China (Shanghai)".into(),
        (false, "Asia/Hong_Kong") => "中国香港".into(),
        (true, "Asia/Hong_Kong") => "Hong Kong".into(),
        (false, "Asia/Taipei") => "台北".into(),
        (true, "Asia/Taipei") => "Taipei".into(),
        (false, "Asia/Tokyo") => "东京".into(),
        (true, "Asia/Tokyo") => "Tokyo".into(),
        (false, "Asia/Seoul") => "首尔".into(),
        (true, "Asia/Seoul") => "Seoul".into(),
        (false, "Asia/Singapore") => "新加坡".into(),
        (true, "Asia/Singapore") => "Singapore".into(),
        (false, "UTC" | "Etc/UTC") => "协调世界时 (UTC)".into(),
        (true, "UTC" | "Etc/UTC") => "Coordinated Universal Time (UTC)".into(),
        (false, "America/New_York") => "纽约（美东）".into(),
        (true, "America/New_York") => "New York (US East)".into(),
        (false, "America/Los_Angeles") => "洛杉矶（美西）".into(),
        (true, "America/Los_Angeles") => "Los Angeles (US West)".into(),
        (false, "America/Chicago") => "芝加哥（美中）".into(),
        (true, "America/Chicago") => "Chicago (US Central)".into(),
        (false, "Europe/London") => "伦敦".into(),
        (true, "Europe/London") => "London".into(),
        (false, "Europe/Paris" | "Europe/Berlin") => "欧洲中部".into(),
        (true, "Europe/Paris" | "Europe/Berlin") => "Central Europe".into(),
        (_, "") => crate::i18n::tr("未设置", "Unset"),
        (_, other) => other.to_string(),
    }
}

/// Common product timezones: (iana_id, chip label in active UI language).
pub fn curated_timezones() -> Vec<(&'static str, String)> {
    let en = crate::i18n::ui_lang() == crate::i18n::UiLang::En;
    vec![
        (
            "Asia/Shanghai",
            if en {
                "Shanghai".into()
            } else {
                "上海".into()
            },
        ),
        (
            "Asia/Tokyo",
            if en {
                "Tokyo".into()
            } else {
                "东京".into()
            },
        ),
        ("UTC", "UTC".into()),
        (
            "America/New_York",
            if en {
                "New York".into()
            } else {
                "纽约".into()
            },
        ),
        (
            "Europe/London",
            if en {
                "London".into()
            } else {
                "伦敦".into()
            },
        ),
    ]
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
        return Err(HostError::new(crate::i18n::tr(
            "日期时间后端不可用（无 timedatectl/date）",
            "Date/time backend unavailable (no timedatectl/date)",
        )));
    }
    let out = run_cmd("timedatectl", &["status"]).or_else(|_| run_cmd("timedatectl", &[]))?;
    let mut st = parse_timedatectl_status(&out);
    st.backend = "timedatectl".into();
    Ok(st)
}

/// Pure: NTP observed must equal want.
pub fn verify_ntp(want: bool, observed: Option<bool>) -> Result<(), String> {
    let en = crate::i18n::ui_lang() == crate::i18n::UiLang::En;
    let on = if en { "on" } else { "开" };
    let off = if en { "off" } else { "关" };
    match observed {
        Some(v) if v == want => Ok(()),
        Some(v) => Err(if en {
            format!(
                "NTP did not become {} (now {})",
                if want { on } else { off },
                if v { on } else { off }
            )
        } else {
            format!(
                "NTP 未变为 {}（当前 {}）",
                if want { on } else { off },
                if v { on } else { off }
            )
        }),
        None => Err(crate::i18n::tr(
            "无法读取 NTP 状态（拒绝宣称成功）",
            "Cannot read NTP state (refusing success)",
        )),
    }
}

/// Pure: timezone string must match want (exact zone id).
pub fn verify_timezone(want: &str, observed: &str) -> Result<(), String> {
    if observed == want {
        Ok(())
    } else if observed.is_empty() {
        Err(crate::i18n::tr(
            "无法读取时区（拒绝宣称成功）",
            "Cannot read timezone (refusing success)",
        ))
    } else {
        Err(crate::i18n::tr(
            &format!("时区未变为 {want}（当前 {observed}）"),
            &format!("Timezone did not become {want} (now {observed})"),
        ))
    }
}

fn poll_datetime_until(
    mut ok: impl FnMut(&DateTimeState) -> bool,
    attempts: u32,
    delay_ms: u64,
) -> Result<DateTimeState, HostError> {
    let mut last_err = HostError::new(crate::i18n::tr(
        "timedatectl 状态未收敛",
        "timedatectl state did not settle",
    ));
    for _ in 0..attempts {
        match probe_datetime() {
            Ok(st) if ok(&st) => return Ok(st),
            Ok(_) => {
                last_err = HostError::new(crate::i18n::tr(
                    "timedatectl 状态未匹配意图",
                    "timedatectl state did not match intent",
                ));
            }
            Err(e) => last_err = e,
        }
        thread::sleep(Duration::from_millis(delay_ms));
    }
    Err(last_err)
}

pub fn set_ntp(enabled: bool) -> Result<(), HostError> {
    if which("timedatectl").is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "timedatectl 不可用，无法切换 NTP",
            "timedatectl unavailable — cannot toggle NTP",
        )));
    }
    let arg = if enabled { "true" } else { "false" };
    let _ = run_cmd("timedatectl", &["set-ntp", arg])?;
    let st = poll_datetime_until(|s| verify_ntp(enabled, s.ntp).is_ok(), 10, 150)?;
    verify_ntp(enabled, st.ntp).map_err(HostError::new)?;
    Ok(())
}

pub fn set_timezone(tz: &str) -> Result<(), HostError> {
    if which("timedatectl").is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "timedatectl 不可用，无法设置时区",
            "timedatectl unavailable — cannot set timezone",
        )));
    }
    if tz.is_empty() || tz.contains(' ') {
        return Err(HostError::new(crate::i18n::tr(
            "非法时区名",
            "Invalid timezone name",
        )));
    }
    let _ = run_cmd("timedatectl", &["set-timezone", tz])?;
    let st = poll_datetime_until(|s| verify_timezone(tz, &s.time_zone).is_ok(), 10, 150)?;
    verify_timezone(tz, &st.time_zone).map_err(HostError::new)?;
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
        crate::i18n::set_ui_lang(crate::i18n::UiLang::Zh);
        let st = parse_timedatectl_status(raw);
        assert_eq!(st.time_zone, "Asia/Shanghai");
        assert_eq!(st.ntp, Some(true));
        assert!(st.local_time.contains("2026"));
        assert!(st.summary.contains("中国") || st.summary.contains("上海"));
        assert!(st.summary.contains("自动对时 开"));
        assert_eq!(timezone_display_name("Asia/Shanghai"), "中国（上海）");
        crate::i18n::set_ui_lang(crate::i18n::UiLang::En);
        assert!(timezone_display_name("Asia/Shanghai").contains("Shanghai"));
        let st_en = parse_timedatectl_status(raw);
        assert!(st_en.summary.contains("Shanghai") || st_en.summary.contains("China"));
        assert!(st_en.summary.contains("Auto sync on"));
        assert!(
            st_en
                .summary
                .chars()
                .all(|c| !('\u{4e00}'..='\u{9fff}').contains(&c)),
            "en datetime summary still has CJK: {}",
            st_en.summary
        );
    }

    #[test]
    fn parse_ntp_service_inactive_not_active() {
        // Regression: "inactive".contains("active") == true was a shipped bug
        assert_eq!(parse_ntp_service_field("active"), Some(true));
        assert_eq!(parse_ntp_service_field(" active\n"), Some(true));
        assert_eq!(parse_ntp_service_field("inactive"), Some(false));
        assert_eq!(parse_ntp_service_field(" inactive "), Some(false));
        assert_eq!(parse_ntp_service_field("n/a"), Some(false));
        assert_eq!(parse_ntp_service_field("failed"), Some(false));
        assert_eq!(parse_ntp_service_field("Failed"), Some(false));
        assert_eq!(parse_ntp_service_field(""), None);
        assert_eq!(parse_ntp_service_field("unknown-state"), None);
    }

    #[test]
    fn parse_timedatectl_ntp_inactive_fixture() {
        let raw = "\
               Local time: Wed 2026-07-30 16:40:00 CST
                Time zone: UTC (UTC, +0000)
System clock synchronized: no
              NTP service: inactive
          RTC in local TZ: no
";
        crate::i18n::set_ui_lang(crate::i18n::UiLang::Zh);
        let st = parse_timedatectl_status(raw);
        assert_eq!(st.ntp, Some(false), "inactive must map to NTP off");
        assert_eq!(st.time_zone, "UTC");
        // set_ntp(false) verify path must accept this observation
        assert!(verify_ntp(false, st.ntp).is_ok());
        assert!(verify_ntp(true, st.ntp).is_err());
        assert!(
            st.summary.contains("自动对时 关") || st.summary.contains("Auto sync off"),
            "summary={}",
            st.summary
        );
        crate::i18n::set_ui_lang(crate::i18n::UiLang::En);
        let st_en = parse_timedatectl_status(raw);
        assert!(
            st_en.summary.contains("Auto sync off"),
            "en summary={}",
            st_en.summary
        );
    }

    #[test]
    fn parse_timedatectl_ntp_na_and_failed_fixtures() {
        let na = "Time zone: Asia/Shanghai\nNTP service: n/a\n";
        assert_eq!(parse_timedatectl_status(na).ntp, Some(false));
        let failed = "Time zone: Asia/Shanghai\nNTP service: failed\n";
        assert_eq!(parse_timedatectl_status(failed).ntp, Some(false));
        assert!(verify_ntp(false, parse_timedatectl_status(na).ntp).is_ok());
    }

    #[test]
    fn verify_ntp_and_timezone_match() {
        assert!(verify_ntp(true, Some(true)).is_ok());
        assert!(verify_ntp(true, Some(false)).is_err());
        assert!(verify_ntp(false, Some(false)).is_ok());
        assert!(verify_ntp(false, Some(true)).is_err());
        assert!(verify_ntp(false, None).is_err());
        assert!(verify_timezone("Asia/Shanghai", "Asia/Shanghai").is_ok());
        assert!(verify_timezone("UTC", "Asia/Shanghai").is_err());
        assert!(verify_timezone("UTC", "").is_err());
    }
}
